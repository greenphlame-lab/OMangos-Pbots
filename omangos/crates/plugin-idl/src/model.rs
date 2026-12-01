//! The declarative data model the plugin contract is defined in.
//!
//! A [`Contract`] is a plain Rust value (see [`crate::contract::v1`]) describing the WIT
//! package: its interfaces, the records/enums/variants/resources they contain, and the
//! `world` that ties them together. Emitters (the [`crate::wit`] generator, and later the SDK
//! and docs generators) walk this model; nobody hand-edits the generated artifacts.
//!
//! The model is intentionally a value tree of `&'static str` and owned `Vec`s: the contract is
//! a compile-time constant, so there is no parsing and no allocation beyond building the tree.

/// A WIT type reference, as it can appear in a record field, a function parameter, or a return.
///
/// Every variant maps onto exactly one WIT spelling ([`crate::wit`]) and, later, one Rust
/// spelling (the SDK generator). The set is deliberately the full Eluna-surface shape —
/// primitives, `option`/`list`/`tuple`/`result`, named user types, and resource handles —
/// rather than just what the Player slice needs, because the generator exists precisely
/// because the ~22-class surface is a known requirement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdlType {
    /// `bool`.
    Bool,
    /// `u8`.
    U8,
    /// `u16`.
    U16,
    /// `u32`.
    U32,
    /// `u64`.
    U64,
    /// `s32`.
    S32,
    /// `s64`.
    S64,
    /// `f32`.
    F32,
    /// `f64`.
    F64,
    /// `string`.
    String,
    /// `option<T>`.
    Option(Box<IdlType>),
    /// `list<T>`.
    List(Box<IdlType>),
    /// `tuple<A, B, ...>`.
    Tuple(Vec<IdlType>),
    /// `result<ok, err>`, with either side optionally absent (`result`, `result<ok>`,
    /// `result<_, err>`).
    Result {
        /// The success payload, or `None` for a bare `result` / `result<_, err>`.
        ok: Option<Box<IdlType>>,
        /// The error payload, or `None` for `result` / `result<ok>`.
        err: Option<Box<IdlType>>,
    },
    /// A named `record`, `enum`, or `variant` declared elsewhere in the contract. WIT spells all
    /// three the same way (the bare kebab name); the distinction lives in the declaration.
    Named(&'static str),
    /// `borrow<resource>` — a handle the guest may use only for the duration of the call.
    Borrow(&'static str),
    /// An owned resource handle (`resource` by bare name in WIT) the guest receives and drops.
    Owned(&'static str),
}

impl IdlType {
    /// `option<self>`.
    #[must_use]
    pub fn option(self) -> Self {
        Self::Option(Box::new(self))
    }

    /// `list<self>`.
    #[must_use]
    pub fn list(self) -> Self {
        Self::List(Box::new(self))
    }
}

/// A named field of a [`Record`] or a payload-carrying [`VariantCase`].
#[derive(Debug, Clone)]
pub struct Field {
    /// Kebab-case field name.
    pub name: &'static str,
    /// The field's type.
    pub ty: IdlType,
}

impl Field {
    /// A field with the given kebab name and type.
    #[must_use]
    pub fn new(name: &'static str, ty: IdlType) -> Self {
        Self { name, ty }
    }
}

/// A WIT `record` — a struct of named fields.
#[derive(Debug, Clone)]
pub struct Record {
    /// Kebab-case record name.
    pub name: &'static str,
    /// Doc comment, rendered as `///` lines above the declaration.
    pub doc: Option<&'static str>,
    /// The record's fields, in declaration order.
    pub fields: Vec<Field>,
}

/// A WIT `enum` — a closed set of unit cases.
#[derive(Debug, Clone)]
pub struct Enum {
    /// Kebab-case enum name.
    pub name: &'static str,
    /// Doc comment.
    pub doc: Option<&'static str>,
    /// The case names, in declaration order.
    pub cases: Vec<&'static str>,
}

/// One case of a [`Variant`], optionally carrying a payload type.
#[derive(Debug, Clone)]
pub struct VariantCase {
    /// Kebab-case case name.
    pub name: &'static str,
    /// The payload type, or `None` for a unit case.
    pub payload: Option<IdlType>,
    /// Doc comment for the case.
    pub doc: Option<&'static str>,
}

/// A WIT `variant` — a tagged union (cases may carry a payload).
#[derive(Debug, Clone)]
pub struct Variant {
    /// Kebab-case variant name.
    pub name: &'static str,
    /// Doc comment.
    pub doc: Option<&'static str>,
    /// The cases, in declaration order.
    pub cases: Vec<VariantCase>,
}

/// The expansion/version at which a method became available (the `@since` marker).
///
/// Carried on every [`Func`] so the generator can gate the surface per core expansion. v1 is
/// `0.1.0`; later tiers bump it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Since(pub &'static str);

impl Default for Since {
    fn default() -> Self {
        Self("0.1.0")
    }
}

/// Whether an event/operation is coherent on the map instance that owns the player, or only on
/// the dedicated world instance (guild, mail, server-tick).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// Dispatched on the instance that owns the player — the only place the shuttle is coherent.
    Map,
    /// Dispatched on the dedicated world instance (map-less events).
    World,
}

/// A named function parameter.
#[derive(Debug, Clone)]
pub struct Param {
    /// Kebab-case parameter name.
    pub name: &'static str,
    /// The parameter's type.
    pub ty: IdlType,
}

impl Param {
    /// A parameter with the given kebab name and type.
    #[must_use]
    pub fn new(name: &'static str, ty: IdlType) -> Self {
        Self { name, ty }
    }
}

/// A WIT function: a free interface function, a resource method, or an exported event. The
/// shape is shared so the model has one notion of "callable".
#[derive(Debug, Clone)]
pub struct Func {
    /// Kebab-case function name.
    pub name: &'static str,
    /// Doc comment.
    pub doc: Option<&'static str>,
    /// Parameters, in order. A resource method's implicit `self` is not listed here.
    pub params: Vec<Param>,
    /// The return type, or `None` for a function returning nothing.
    pub ret: Option<IdlType>,
    /// The version this function became available at.
    pub since: Since,
    /// The dispatch scope of the event (meaningful for exported events; `Map` for plain methods).
    pub scope: Scope,
}

impl Func {
    /// A map-scoped function at the default `@since`, no doc, no params, no return — build the
    /// rest with the `with_*` setters.
    #[must_use]
    pub fn new(name: &'static str) -> Self {
        Self {
            name,
            doc: None,
            params: Vec::new(),
            ret: None,
            since: Since::default(),
            scope: Scope::Map,
        }
    }

    /// Sets the doc comment.
    #[must_use]
    pub fn doc(mut self, doc: &'static str) -> Self {
        self.doc = Some(doc);
        self
    }

    /// Sets the parameter list.
    #[must_use]
    pub fn params(mut self, params: Vec<Param>) -> Self {
        self.params = params;
        self
    }

    /// Sets the return type.
    #[must_use]
    pub fn returns(mut self, ret: IdlType) -> Self {
        self.ret = Some(ret);
        self
    }

    /// Sets the `@since` marker.
    #[must_use]
    pub fn since(mut self, since: Since) -> Self {
        self.since = since;
        self
    }

    /// Sets the dispatch scope.
    #[must_use]
    pub fn scope(mut self, scope: Scope) -> Self {
        self.scope = scope;
        self
    }
}

/// A WIT `resource` — the IDL's notion of a class. Methods execute host-side against real world
/// state; `parent` records the (flattened) Eluna class hierarchy for the SDK generator.
#[derive(Debug, Clone)]
pub struct Resource {
    /// Kebab-case resource name.
    pub name: &'static str,
    /// The parent class in the Eluna hierarchy (`unit` for `player`/`creature`), if any. Recorded
    /// for SDK generation; WIT itself has no resource inheritance, so the surface is flattened.
    pub parent: Option<&'static str>,
    /// Doc comment.
    pub doc: Option<&'static str>,
    /// The resource's methods.
    pub methods: Vec<Func>,
}

/// A WIT `use` import within an interface (`use game-types.{registration};`).
#[derive(Debug, Clone)]
pub struct Use {
    /// The interface being imported from.
    pub interface: &'static str,
    /// The items pulled into scope.
    pub items: Vec<&'static str>,
}

/// A WIT `interface` — a named group of types and functions.
#[derive(Debug, Clone, Default)]
pub struct Interface {
    /// Kebab-case interface name.
    pub name: &'static str,
    /// Doc comment.
    pub doc: Option<&'static str>,
    /// `use` imports.
    pub uses: Vec<Use>,
    /// `record` declarations.
    pub records: Vec<Record>,
    /// `enum` declarations.
    pub enums: Vec<Enum>,
    /// `variant` declarations.
    pub variants: Vec<Variant>,
    /// `resource` declarations.
    pub resources: Vec<Resource>,
    /// Free interface functions.
    pub funcs: Vec<Func>,
}

/// A WIT `world` — what a plugin component imports and exports.
#[derive(Debug, Clone)]
pub struct World {
    /// Kebab-case world name.
    pub name: &'static str,
    /// Imported interface names.
    pub imports: Vec<&'static str>,
    /// Exported interface names.
    pub exports: Vec<&'static str>,
}

/// The whole contract: a WIT package, its interfaces, and the plugin world.
#[derive(Debug, Clone)]
pub struct Contract {
    /// The WIT package id, e.g. `mangos:scripting@0.1.0`.
    pub package: &'static str,
    /// The interfaces in declaration order.
    pub interfaces: Vec<Interface>,
    /// The plugin world.
    pub world: World,
}
