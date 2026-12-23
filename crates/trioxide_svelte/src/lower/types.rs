//! TypeScript types.

use oxc_ast::ast::{
    Declaration, PropertyKey, TSLiteral, TSSignature, TSType, TSTypeName, TSTypeReference,
};
use oxc_span::GetSpan as _;
use trioxide_common::Span;

use super::{Lowered, Lowerer, Prop, declaration, unsupported};
use crate::types::{Nullish, Type};

const EVENTS: &[&str] = &[
    "Event",
    "FocusEvent",
    "InputEvent",
    "KeyboardEvent",
    "MouseEvent",
    "PointerEvent",
    "SubmitEvent",
];

impl<'a> Lowerer<'a> {
    pub(super) fn resolve(&mut self, ty: &'a TSType<'a>) -> Lowered<Type> {
        self.resolve_named(ty, "Object")
    }

    /// `name` is what to call an object type written out here.
    fn resolve_named(&mut self, ty: &'a TSType<'a>, name: &str) -> Lowered<Type> {
        Ok(match ty {
            TSType::TSNumberKeyword(_) => Type::Number,
            TSType::TSStringKeyword(_) => Type::String,
            TSType::TSBooleanKeyword(_) => Type::Boolean,
            TSType::TSVoidKeyword(_) => Type::Void,
            TSType::TSNullKeyword(_) => Type::Missing(Nullish::Null),
            TSType::TSUndefinedKeyword(_) => Type::Missing(Nullish::Undefined),
            TSType::TSParenthesizedType(inner) => {
                return self.resolve_named(&inner.type_annotation, name);
            }
            TSType::TSArrayType(array) => {
                Type::Array(Box::new(self.resolve_named(&array.element_type, name)?))
            }
            TSType::TSLiteralType(literal) => match &literal.literal {
                TSLiteral::StringLiteral(_) => Type::String,
                TSLiteral::NumericLiteral(_) => Type::Number,
                TSLiteral::BooleanLiteral(_) => Type::Boolean,
                _ => return unsupported(ty.span(), "this type isn't supported"),
            },
            TSType::TSUnionType(union) => {
                let mut out: Option<Type> = None;
                for member in &union.types {
                    let member = self.resolve_named(member, name)?;
                    out = Some(match out {
                        None => member,
                        Some(out) => match unify(&out, &member) {
                            Some(ty) => ty,
                            None => {
                                return unsupported(
                                    ty.span(),
                                    "a union can only be of one type, and `null` or `undefined`",
                                );
                            }
                        },
                    });
                }
                out.unwrap_or(Type::Void)
            }
            TSType::TSFunctionType(function) => {
                let mut params = Vec::new();
                for param in &function.params.items {
                    let Some(annotation) = &param.type_annotation else {
                        return unsupported(param.span, "this parameter needs a type");
                    };
                    params.push(self.resolve(&annotation.type_annotation)?);
                }
                let ret = self.resolve(&function.return_type.type_annotation)?;
                Type::Function(params, Box::new(ret))
            }
            TSType::TSTypeLiteral(literal) => {
                let fields = self.members(&literal.members)?;
                self.object(name, fields)
            }
            TSType::TSTypeReference(reference) => return self.reference(reference),
            _ => return unsupported(ty.span(), "this type isn't supported"),
        })
    }

    fn object(&mut self, name: &str, fields: Vec<Prop>) -> Type {
        let fields = fields
            .into_iter()
            .map(|field| (field.name, optional_type(field.ty, field.optional)))
            .collect();
        self.objects.intern(name, fields)
    }

    pub(super) fn members(&mut self, members: &'a [TSSignature<'a>]) -> Lowered<Vec<Prop>> {
        let mut out = Vec::new();
        for member in members {
            let TSSignature::TSPropertySignature(property) = member else {
                return unsupported(member.span(), "only plain properties are supported");
            };
            let name = match &property.key {
                PropertyKey::StaticIdentifier(id) => id.name.to_string(),
                key => return unsupported(key.span(), "this key isn't supported"),
            };
            let Some(annotation) = &property.type_annotation else {
                return unsupported(property.span, "this property needs a type");
            };
            out.push(Prop {
                name,
                ty: self.resolve(&annotation.type_annotation)?,
                optional: property.optional,
            });
        }
        Ok(out)
    }

    fn reference(&mut self, reference: &'a TSTypeReference<'a>) -> Lowered<Type> {
        let TSTypeName::IdentifierReference(id) = &reference.type_name else {
            return unsupported(reference.span, "this type isn't supported");
        };
        let name = id.name.as_str();
        if let Some(arguments) = &reference.type_arguments {
            if let ("Array", [item]) = (name, arguments.params.as_slice()) {
                return Ok(Type::Array(Box::new(self.resolve(item)?)));
            }
            return unsupported(reference.span, "generic types aren't supported");
        }
        let unit = self.unit;
        if let Some(ty) = self.type_of(unit, name, reference.span)? {
            return Ok(ty);
        }
        if EVENTS.contains(&name) {
            return Ok(Type::Event);
        }
        let from_svelte = self.units[unit]
            .imports
            .get(name)
            .is_some_and(|import| import.specifier == "svelte" && import.imported == "Snippet");
        if from_svelte {
            return Ok(Type::Children);
        }
        unsupported(reference.span, format!("the type `{name}` isn't supported"))
    }

    /// The type `name` means in `unit`, if it is declared or imported there.
    fn type_of(&mut self, unit: usize, name: &str, span: Span) -> Lowered<Option<Type>> {
        let key = (unit, name.to_string());
        if self.resolving.contains(&key) {
            return unsupported(span, "recursive types aren't supported");
        }
        for statement in self.units[unit].body {
            let is = |id: &str| id == name;
            let found = match declaration(statement) {
                Some(Declaration::TSTypeAliasDeclaration(alias)) if is(&alias.id.name) => {
                    if alias.type_parameters.is_some() {
                        return unsupported(span, "generic types aren't supported");
                    }
                    self.within(key, |this| this.resolve_named(&alias.type_annotation, name))
                }
                Some(Declaration::TSInterfaceDeclaration(interface)) if is(&interface.id.name) => {
                    if interface.type_parameters.is_some() || !interface.extends.is_empty() {
                        return unsupported(
                            span,
                            "generic interfaces and `extends` aren't supported",
                        );
                    }
                    self.within(key, |this| {
                        let fields = this.members(&interface.body.body)?;
                        Ok(this.object(name, fields))
                    })
                }
                _ => continue,
            };
            return found.map(Some);
        }
        let import = self.units[unit].imports.get(name);
        let Some((target, imported)) =
            import.and_then(|import| Some((import.target?, import.imported.clone())))
        else {
            return Ok(None);
        };
        self.type_of(target, &imported, span)
    }

    /// Resolves the declaration of a named type, in its own unit.
    fn within(
        &mut self,
        key: (usize, String),
        resolve: impl FnOnce(&mut Self) -> Lowered<Type>,
    ) -> Lowered<Type> {
        let current = std::mem::replace(&mut self.unit, key.0);
        self.resolving.push(key);
        let mut result = resolve(self);
        self.resolving.pop();
        if self.unit != current
            && let Err(error) = result
        {
            // Its position is in the other file.
            result = unsupported(error.span, "");
            self.record(Err(error));
        }
        self.unit = current;
        result
    }

    /// The fields of a props type, which, unlike other object types, stays separate values.
    pub(super) fn props_type(&mut self, ty: &'a TSType<'a>) -> Lowered<Vec<Prop>> {
        match ty {
            TSType::TSTypeLiteral(literal) => self.members(&literal.members),
            TSType::TSTypeReference(reference) => {
                let TSTypeName::IdentifierReference(id) = &reference.type_name else {
                    return unsupported(reference.span, "this type isn't supported");
                };
                let name = id.name.as_str();
                let generated = self.units[self.unit]
                    .imports
                    .get(name)
                    .is_some_and(|import| import.specifier == "./$types");
                if generated && name == "LayoutProps" {
                    return Ok(vec![Prop {
                        name: "children".into(),
                        ty: Type::Children,
                        optional: false,
                    }]);
                }
                if generated && name == "PageProps" {
                    let data = self.data.get(&self.unit);
                    return Ok(data
                        .map(|ty| Prop {
                            name: "data".into(),
                            ty: ty.clone(),
                            optional: false,
                        })
                        .into_iter()
                        .collect());
                }
                for statement in self.units[self.unit].body {
                    if let Some(Declaration::TSInterfaceDeclaration(interface)) =
                        declaration(statement)
                        && interface.id.name == name
                        && interface.extends.is_empty()
                    {
                        return self.members(&interface.body.body);
                    }
                }
                unsupported(
                    reference.span,
                    "props must have a type written out here, an interface of this component, \
                     `PageProps` or `LayoutProps`",
                )
            }
            _ => unsupported(ty.span(), "props must have an object type"),
        }
    }
}

/// The type of a property that may be missing.
pub(super) fn optional_type(ty: Type, optional: bool) -> Type {
    match ty {
        Type::Maybe(_, Nullish::Undefined) => ty,
        ty if optional => ty.maybe(Nullish::Undefined),
        ty => ty,
    }
}

/// The type of something that is either.
pub(super) fn unify(a: &Type, b: &Type) -> Option<Type> {
    match (a, b) {
        (a, b) if a == b => Some(a.clone()),
        (Type::Missing(_), Type::Missing(_)) => None,
        (Type::Missing(missing), Type::Maybe(ty, nullish))
        | (Type::Maybe(ty, nullish), Type::Missing(missing)) => {
            (missing == nullish).then(|| Type::Maybe(ty.clone(), *nullish))
        }
        (Type::Missing(missing), ty) | (ty, Type::Missing(missing)) => {
            Some(ty.clone().maybe(*missing))
        }
        (Type::Maybe(ty, nullish), other) | (other, Type::Maybe(ty, nullish)) if **ty == *other => {
            Some(Type::Maybe(ty.clone(), *nullish))
        }
        _ => None,
    }
}
