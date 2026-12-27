//! The kinds of values that tests such as `typeof it === "string"` tell apart.

/// Some of the kinds of values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Kinds(u16);

/// Each kind, with the letter that names of copies have for it and the TypeScript type of its
/// values. The last one has none.
const ALL: [(Kinds, char, &str); 10] = [
    (Kinds::STRING, 's', "string"),
    (Kinds::NUMBER, 'n', "number"),
    (Kinds::BOOLEAN, 'b', "boolean"),
    (Kinds::BIGINT, 'i', "bigint"),
    (Kinds::SYMBOL, 'y', "symbol"),
    (Kinds::UNDEFINED, 'u', "undefined"),
    (Kinds::NULL, 'z', "null"),
    (
        Kinds::FUNCTION,
        'f',
        "((...all: any[]) => any) | (abstract new (...all: any[]) => any)",
    ),
    (Kinds::ARRAY, 'l', "readonly any[]"),
    (Kinds::OBJECT, 'o', ""),
];

impl Kinds {
    pub(crate) const NONE: Self = Self(0);
    pub(crate) const STRING: Self = Self(1);
    pub(crate) const NUMBER: Self = Self(1 << 1);
    pub(crate) const BOOLEAN: Self = Self(1 << 2);
    pub(crate) const BIGINT: Self = Self(1 << 3);
    pub(crate) const SYMBOL: Self = Self(1 << 4);
    pub(crate) const UNDEFINED: Self = Self(1 << 5);
    pub(crate) const NULL: Self = Self(1 << 6);
    pub(crate) const FUNCTION: Self = Self(1 << 7);
    pub(crate) const ARRAY: Self = Self(1 << 8);
    /// An object that is neither an array nor a function.
    pub(crate) const OBJECT: Self = Self(1 << 9);
    pub(crate) const ANY: Self = Self((1 << 10) - 1);
    pub(crate) const NULLISH: Self = Self::UNDEFINED.or(Self::NULL);

    pub(crate) const fn or(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub(crate) const fn and(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    pub(crate) const fn others(self) -> Self {
        Self(!self.0 & Self::ANY.0)
    }

    pub(crate) const fn is_in(self, other: Self) -> bool {
        self.0 & !other.0 == 0
    }

    /// Those that `typeof` gives a name.
    pub(crate) fn of_name(name: &str) -> Option<Self> {
        Some(match name {
            "object" => Self::NULL.or(Self::ARRAY).or(Self::OBJECT),
            "function" => Self::FUNCTION,
            "undefined" => Self::UNDEFINED,
            "string" => Self::STRING,
            "number" => Self::NUMBER,
            "boolean" => Self::BOOLEAN,
            "bigint" => Self::BIGINT,
            "symbol" => Self::SYMBOL,
            _ => return None,
        })
    }

    fn all(self) -> impl Iterator<Item = (Self, char, &'static str)> {
        ALL.into_iter().filter(move |it| it.0.is_in(self))
    }

    /// A short name: the letters of these kinds, or those of the others as capitals.
    pub(crate) fn letters(self) -> String {
        let others = self.others();
        if self.0.count_ones() <= others.0.count_ones() {
            self.all().map(|it| it.1).collect()
        } else {
            others.all().map(|it| it.1.to_ascii_uppercase()).collect()
        }
    }

    /// What makes `ty`, the source text of a type, the type of its values of these kinds: what to
    /// write before and after it. `is_known` is false for `any` and `unknown`.
    pub(crate) fn narrowed(self, ty: &str, is_known: bool) -> Option<String> {
        let types = |kinds: Self| {
            let types: Vec<&str> = kinds.all().map(|it| it.2).collect();
            types.join(" | ")
        };
        if Self::OBJECT.is_in(self) {
            let others = types(self.others());
            return (is_known && !others.is_empty()).then(|| format!("Exclude<{ty}, {others}>"));
        }
        let own = types(self);
        if !is_known || self == Self::UNDEFINED {
            return Some(own);
        }
        // `string` is a `{ length: number }`, which `Extract` doesn't find.
        Some(format!(
            "([Extract<{ty}, {own}>] extends [never] ? {own} : Extract<{ty}, {own}>)"
        ))
    }
}

/// Whether a primitive value, an array or a function has a property of a name, so that it could be
/// a value of an interface with that.
pub(crate) fn is_of_built_ins(name: &str) -> bool {
    matches!(
        name,
        "length"
            | "at"
            | "concat"
            | "copyWithin"
            | "entries"
            | "every"
            | "fill"
            | "filter"
            | "find"
            | "findIndex"
            | "findLast"
            | "findLastIndex"
            | "flat"
            | "flatMap"
            | "forEach"
            | "includes"
            | "indexOf"
            | "join"
            | "keys"
            | "lastIndexOf"
            | "map"
            | "pop"
            | "push"
            | "reduce"
            | "reduceRight"
            | "reverse"
            | "shift"
            | "slice"
            | "some"
            | "sort"
            | "splice"
            | "toLocaleString"
            | "toReversed"
            | "toSorted"
            | "toSpliced"
            | "toString"
            | "unshift"
            | "values"
            | "with"
            | "constructor"
            | "valueOf"
            | "hasOwnProperty"
            | "isPrototypeOf"
            | "propertyIsEnumerable"
            // Functions.
            | "name"
            | "call"
            | "apply"
            | "bind"
            | "arguments"
            | "caller"
            | "prototype"
            // Strings and symbols.
            | "charAt"
            | "charCodeAt"
            | "codePointAt"
            | "endsWith"
            | "isWellFormed"
            | "localeCompare"
            | "match"
            | "matchAll"
            | "normalize"
            | "padEnd"
            | "padStart"
            | "repeat"
            | "replace"
            | "replaceAll"
            | "search"
            | "split"
            | "startsWith"
            | "substr"
            | "substring"
            | "toLocaleLowerCase"
            | "toLocaleUpperCase"
            | "toLowerCase"
            | "toUpperCase"
            | "toWellFormed"
            | "trim"
            | "trimEnd"
            | "trimLeft"
            | "trimRight"
            | "trimStart"
            | "description"
            // Numbers.
            | "toExponential"
            | "toFixed"
            | "toPrecision"
    ) || name.bytes().all(|it| it.is_ascii_digit())
}
