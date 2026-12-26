//! Classes.

use oxc_ast::ast::{
    Class, ClassElement, Expression, MethodDefinitionKind, PropertyKey as AstPropertyKey,
};
use oxc_span::Span;

use super::{
    super::code::{Layout, LayoutKind, MethodKind, Op, Prefix, VariableKind},
    Compiler,
    function::Initializer,
};
use crate::PropertyKey;

impl<'a> Compiler<'a, '_> {
    /// Pushes a class. One without a name of its own gets `name`, or that of the key at the top.
    pub(super) fn class(&mut self, class: &Class<'a>, name: Option<&PropertyKey>) {
        let was_strict = std::mem::replace(&mut self.is_strict, true);
        let own_name = class.id.as_ref().map(|id| id.name.as_str());
        self.class_scope(class, own_name);

        let is_derived = class.heritage.is_some();
        let named_by_key = own_name.is_none() && name.is_none();
        let name = own_name.map(PropertyKey::from).or_else(|| name.cloned());
        let name = name.unwrap_or_else(|| "".into());
        let constructor = class.body.body.iter().find_map(|element| match element {
            ClassElement::MethodDefinition(it) if it.kind == MethodDefinitionKind::Constructor => {
                Some(&*it.value)
            }
            _ => None,
        });
        let constructor = self.constructor(constructor, is_derived, &name, class.span);
        if let Some(heritage) = &class.heritage {
            self.expression(&heritage.expression);
        }
        self.emit(Op::StartClass {
            constructor,
            is_derived,
            named_by_key,
        });
        for element in &class.body.body {
            self.element(element);
        }
        self.emit(Op::SetElements);
        if let Some(name) = own_name {
            self.emit(Op::Pick(1));
            self.initialize(name);
        }
        self.emit(Op::FinishClass);
        self.pop_scope();
        self.is_strict = was_strict;
    }

    /// The scope with the class's own name and its private names.
    fn class_scope(&mut self, class: &Class<'a>, name: Option<&str>) {
        let layout = Layout::new(LayoutKind::Slots);
        if let Some(name) = name {
            layout.declare(name, VariableKind::Const);
        }
        let mut private = Vec::new();
        for element in &class.body.body {
            let key = match element {
                ClassElement::MethodDefinition(it) => &it.key,
                ClassElement::PropertyDefinition(it) => &it.key,
                ClassElement::AccessorProperty(it) => &it.key,
                _ => continue,
            };
            if let AstPropertyKey::PrivateIdentifier(id) = key {
                let name = format!("#{}", id.name);
                if !private.contains(&name) {
                    layout.declare(&name, VariableKind::Const);
                    private.push(name);
                }
            }
        }
        self.push_scope(layout);
        for name in private {
            let text = self.value(name.as_str().into());
            self.emit(Op::NewPrivateName(text));
            self.initialize_hidden(&name);
        }
    }

    /// Initialises a name that programs can't write.
    fn initialize_hidden(&mut self, name: &str) {
        let place = self.find_hidden(name).expect("declared before");
        self.emit(Op::InitializeSlot(place));
    }

    fn element(&mut self, element: &ClassElement<'a>) {
        match element {
            ClassElement::StaticBlock(block) => {
                let function = self.initializer(Initializer::Block(&block.body), block.span);
                self.emit(Op::Function(function));
                self.emit(Op::StaticBlock);
            }
            ClassElement::MethodDefinition(it) => {
                let (kind, prefix) = match it.kind {
                    MethodDefinitionKind::Constructor => return,
                    MethodDefinitionKind::Method => (MethodKind::Method, Prefix::None),
                    MethodDefinitionKind::Get => (MethodKind::Getter, Prefix::Get),
                    MethodDefinitionKind::Set => (MethodKind::Setter, Prefix::Set),
                };
                if !it.decorators.is_empty() {
                    return self.unexpected();
                }
                if let AstPropertyKey::PrivateIdentifier(id) = &it.key {
                    self.private_name(id.name.as_str());
                    // The function is named after the text, not the name's symbol.
                    let key = self.name(&format!("#{}", id.name));
                    self.emit(Op::Key(key));
                    let function = self.method(&it.value, it.span, true);
                    self.emit(Op::FunctionForKey(function, prefix));
                    self.emit(Op::Push(1));
                    self.emit(Op::Pop);
                    self.emit(Op::PrivateMethod {
                        is_static: it.r#static,
                        kind,
                    });
                    return;
                }
                // The constructor is below its prototype.
                if it.r#static {
                    self.emit(Op::Pick(1));
                } else {
                    self.emit(Op::Dup);
                }
                self.property_key(&it.key);
                let function = self.method(&it.value, it.span, true);
                self.emit(Op::FunctionForKey(function, prefix));
                self.emit(Op::DefineMethod(kind, false));
                self.emit(Op::Pop);
            }
            ClassElement::PropertyDefinition(it) => {
                if !it.decorators.is_empty() {
                    return self.unexpected();
                }
                self.field(&it.key, it.value.as_ref(), it.r#static, it.span);
            }
            ClassElement::AccessorProperty(_) | ClassElement::TSIndexSignature(_) => {
                self.unexpected();
            }
        }
    }

    fn field(
        &mut self,
        key: &AstPropertyKey<'a>,
        value: Option<&Expression<'a>>,
        is_static: bool,
        span: Span,
    ) {
        let mut kept = None;
        let name = if let AstPropertyKey::PrivateIdentifier(id) = key {
            self.private_name(id.name.as_str());
            Some(format!("#{}", id.name).as_str().into())
        } else {
            let name = Self::static_key(key);
            self.property_key(key);
            if name.is_none() && value.is_some_and(Self::is_anonymous) {
                // Its initialiser needs the key later, to name the function.
                let hidden = self.unique("key");
                let layout = self.scopes.last().expect("the class has a scope");
                layout.declare(&hidden, VariableKind::Const);
                self.emit(Op::Dup);
                self.initialize_hidden(&hidden);
                kept = Some(hidden);
            }
            name
        };
        if let Some(value) = value {
            let empty = PropertyKey::from("");
            let body = match &kept {
                Some(key) => Initializer::NamedByKey(value, key),
                None => Initializer::Named(value, name.as_ref().unwrap_or(&empty)),
            };
            let function = self.initializer(body, span);
            self.emit(Op::Function(function));
        }
        self.emit(Op::Field {
            is_static,
            has_initializer: value.is_some(),
            is_private: matches!(key, AstPropertyKey::PrivateIdentifier(_)),
        });
    }
}
