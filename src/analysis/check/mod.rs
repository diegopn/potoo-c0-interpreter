use std::collections::{HashMap, HashSet, hash_map::Entry};

use crate::{
    CheckOptions, Diagnostic, Location, SourceOrigin, SourceOrigins, libraries,
    syntax::{
        Binding, Contract, ContractKind, Declaration, Expression, ExpressionKind, Function,
        Statement, StatementKind, Type,
    },
};

#[derive(Default)]
pub(crate) struct CallTarget<'a> {
    pub(crate) definition: Option<&'a Function>,
    pub(crate) annotations: Vec<&'a Function>,
    pub(crate) native: bool,
}

impl CallTarget<'_> {
    fn defined(&self) -> bool {
        self.native || self.definition.is_some()
    }
}

pub(crate) struct Checked<'a> {
    pub(crate) functions: HashMap<&'a str, CallTarget<'a>>,
    pub(crate) structures: HashMap<&'a str, &'a [Binding]>,
}

struct Signature<'a> {
    result: Type,
    parameters: Vec<Type>,
    target: CallTarget<'a>,
}

#[derive(Clone, Copy)]
struct Variable<'a> {
    ty: &'a Type,
    initialized: bool,
}

type Variables<'a> = HashMap<&'a str, Variable<'a>>;

struct HeaderImports<'a>(HashMap<&'a str, HashSet<&'a str>>);

impl<'a> HeaderImports<'a> {
    fn from_sources(sources: &'a [SourceOrigins]) -> Self {
        let mut imports = HashMap::<&str, HashSet<&str>>::new();
        for source in sources {
            // File imports already carry their enclosing header's route.
            for route in &source.routes {
                if let SourceOrigin::LibraryHeader(library) = route {
                    imports
                        .entry(library)
                        .or_default()
                        .extend(source.library_imports.iter().map(String::as_str));
                }
            }
        }
        Self(imports)
    }

    fn exposes_layout(&self, library: &str, layout: &SourceOrigins) -> bool {
        if layout.routes.contains(&SourceOrigin::Builtin) {
            return true;
        }
        let mut pending = vec![library];
        let mut visited = HashSet::new();
        while let Some(header) = pending.pop() {
            if !visited.insert(header) {
                continue;
            }
            if layout.routes.iter().any(
                |route| matches!(route, SourceOrigin::LibraryHeader(name) if name.as_ref() == header),
            ) {
                return true;
            }
            if let Some(imports) = self.0.get(header) {
                pending.extend(imports.iter().copied());
            }
        }
        false
    }
}

pub(crate) fn validate<'a>(
    declarations: &'a [Declaration],
    origins: &'a [SourceOrigins],
    options: CheckOptions,
) -> Result<Checked<'a>, Diagnostic> {
    let mut checker = Checker {
        signatures: HashMap::new(),
        structures: HashMap::new(),
        origins,
        opaque: HashMap::new(),
        format_forms: HashSet::new(),
        aliases: HashSet::new(),
        referenced: Vec::new(),
        annotation_calls: Vec::new(),
        annotation: None,
        return_type: &Type::Int,
        protected: HashSet::new(),
    };

    checker.signatures.insert(
        "main",
        Signature {
            result: Type::Int,
            parameters: Vec::new(),
            target: CallTarget::default(),
        },
    );
    let header_imports = HeaderImports::from_sources(origins);
    // Ownership depends on the complete interface. Field uses are checked in source order below.
    let mut header_layouts = HashMap::new();
    for declaration in declarations {
        if let Declaration::Struct {
            name,
            fields: Some(_),
            location,
        } = declaration
        {
            let source = &origins[location.source_id];
            if source.has_header_route() {
                header_layouts.insert(name.as_str(), source);
            }
        }
    }
    let mut ensured_parameters = HashMap::<&str, HashSet<usize>>::new();
    for declaration in declarations {
        match declaration {
            Declaration::Struct {
                location,
                name,
                fields: None,
            } => {
                for origin in origins[location.source_id].declaring_roles() {
                    let owner = match origin {
                        SourceOrigin::Builtin => None,
                        SourceOrigin::LibraryHeader(library)
                            if !header_layouts.get(name.as_str()).is_some_and(|layout| {
                                header_imports.exposes_layout(library, layout)
                            }) =>
                        {
                            Some(library.as_ref())
                        }
                        _ => continue,
                    };
                    checker.opaque.entry(name).or_default().insert(owner);
                }
            }
            Declaration::Function(function) => {
                if function.native && libraries::is_formatted(&function.name) {
                    checker.format_forms.insert(&function.name);
                }
                for contract in function
                    .contracts
                    .iter()
                    .filter(|c| c.kind == ContractKind::Ensures)
                {
                    contract.expression.visit(&mut |expression| {
                        if let ExpressionKind::Variable(name) = &expression.kind
                            && let Some(index) =
                                function.parameters.iter().position(|p| p.name == *name)
                        {
                            ensured_parameters
                                .entry(&function.name)
                                .or_default()
                                .insert(index);
                        }
                    });
                }
            }
            Declaration::Struct { .. } | Declaration::Alias(_) => {}
        }
    }

    for declaration in declarations {
        match declaration {
            Declaration::Function(function) => {
                checker.function(function, ensured_parameters.get(function.name.as_str()))?;
            }
            Declaration::Struct {
                location,
                name,
                fields: Some(fields),
            } => {
                checker.structure(*location, name, fields)?;
            }
            Declaration::Struct { fields: None, .. } => {}
            Declaration::Alias(alias) => {
                well_formed_type(&alias.ty, false, alias.location)?;
                if checker.signatures.contains_key(alias.name.as_str()) {
                    return Err(alias
                        .location
                        .error(format!("type '{}' conflicts with a function", alias.name)));
                }
                checker.aliases.insert(&alias.name);
            }
        }
    }

    if !checker.signatures["main"].target.defined() {
        return Err(Location::start(0).error("function 'main' has no definition"));
    }
    for (name, location) in checker.referenced {
        if !checker.signatures[name].target.defined() {
            return Err(location.error(format!("function '{name}' has no definition")));
        }
    }
    let checked = Checked {
        structures: checker
            .structures
            .into_iter()
            .map(|(name, layout)| (name, layout.fields))
            .collect(),
        functions: checker
            .signatures
            .into_iter()
            .filter_map(|(name, signature)| {
                signature
                    .target
                    .defined()
                    .then_some((name, signature.target))
            })
            .collect(),
    };
    if options.check_purity {
        super::purity::validate(&checked, &checker.annotation_calls)?;
    }
    Ok(checked)
}

struct Checker<'a> {
    signatures: HashMap<&'a str, Signature<'a>>,
    structures: HashMap<&'a str, StructLayout<'a>>,
    origins: &'a [SourceOrigins],
    opaque: HashMap<&'a str, HashSet<Option<&'a str>>>,
    format_forms: HashSet<&'a str>,
    aliases: HashSet<&'a str>,
    referenced: Vec<(&'a str, Location)>,
    annotation_calls: Vec<(&'a str, Location)>,
    annotation: Option<ContractKind>,
    return_type: &'a Type,
    protected: HashSet<&'a str>,
}

struct StructLayout<'a> {
    fields: &'a [Binding],
    source_id: usize,
    private_to: Option<&'a str>,
}

fn require(actual: Type, expected: &Type, location: Location) -> Result<(), Diagnostic> {
    if expected.accepts(&actual) {
        Ok(())
    } else {
        Err(location.error(format!("expected {expected}, found {actual}")))
    }
}

fn well_formed_type(ty: &Type, return_type: bool, location: Location) -> Result<(), Diagnostic> {
    match ty {
        Type::Void if !return_type => {
            Err(location.error("only a function's return type may be void"))
        }
        Type::Pointer(ty) | Type::Array(ty) => well_formed_type(ty, false, location),
        _ => Ok(()),
    }
}

fn small(ty: &Type, location: Location) -> Result<(), Diagnostic> {
    if ty.is_small() {
        Ok(())
    } else {
        Err(location.error(format!("expected a small type, found {ty}")))
    }
}

fn read(variable: Variable<'_>, name: &str, location: Location) -> Result<Type, Diagnostic> {
    if variable.initialized {
        Ok(variable.ty.clone())
    } else {
        Err(location.error(format!("variable '{name}' may be uninitialized")))
    }
}

fn binary_type(
    operator: &str,
    left: Type,
    right: Type,
    location: Location,
) -> Result<Type, Diagnostic> {
    let ty = if right.accepts(&left) {
        right
    } else {
        require(right, &left, location)?;
        left
    };
    let result = match (operator, &ty) {
        (
            "==" | "!=",
            Type::Int | Type::Bool | Type::Char | Type::Pointer(_) | Type::Array(_) | Type::Null,
        )
        | ("<" | "<=" | ">" | ">=", Type::Int | Type::Char)
        | ("&&" | "||", Type::Bool) => Type::Bool,
        ("+" | "-" | "*" | "/" | "%" | "&" | "|" | "^" | "<<" | ">>", Type::Int) => Type::Int,
        _ => {
            return Err(location.error(format!(
                "operator '{operator}' does not accept {ty} operands"
            )));
        }
    };
    Ok(result)
}

mod declarations;
mod expressions;
mod statements;
