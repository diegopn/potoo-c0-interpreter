use super::*;

impl<'a> Checker<'a> {
    pub(super) fn declare(
        &self,
        variables: &mut Variables<'a>,
        binding: &'a Binding,
        initialized: bool,
    ) -> Result<(), Diagnostic> {
        well_formed_type(&binding.ty, false, binding.location)?;
        small(&binding.ty, binding.location)?;
        if self.aliases.contains(binding.name.as_str()) {
            return Err(binding
                .location
                .error(format!("variable '{}' conflicts with a type", binding.name)));
        }
        if libraries::is_formatted(&binding.name)
            && self
                .signatures
                .get(binding.name.as_str())
                .is_some_and(|signature| signature.target.native)
        {
            return Err(binding.location.error(format!(
                "'{}' is a reserved library format form",
                binding.name
            )));
        }
        match variables.entry(&binding.name) {
            Entry::Occupied(_) => Err(binding
                .location
                .error(format!("variable '{}' is already in scope", binding.name))),
            Entry::Vacant(entry) => {
                entry.insert(Variable {
                    ty: &binding.ty,
                    initialized,
                });
                Ok(())
            }
        }
    }

    pub(super) fn layout(
        &self,
        name: &str,
        location: Location,
    ) -> Result<&'a [Binding], Diagnostic> {
        self.structures
            .get(name)
            .filter(|layout| {
                layout.private_to.is_none_or(|owner| {
                    layout.source_id == location.source_id
                        || self.origins[location.source_id].belongs_to(owner)
                })
            })
            .map(|layout| layout.fields)
            .ok_or_else(|| location.error(format!("struct '{name}' has no visible definition")))
    }

    pub(super) fn require_layout(&self, ty: &Type, location: Location) -> Result<(), Diagnostic> {
        if let Type::Struct(name) = ty {
            self.layout(name, location)?;
        }
        Ok(())
    }

    pub(super) fn private_struct_owner(
        &self,
        name: &str,
        location: Location,
    ) -> Result<Option<&'a str>, Diagnostic> {
        let origins = &self.origins[location.source_id];
        let reserved = self.opaque.get(name);
        let opaque_error =
            || location.error(format!("struct '{name}' is opaque outside its library"));
        if reserved.is_some_and(|owners| owners.contains(&None)) {
            return Err(opaque_error());
        }
        if origins.routes.contains(&SourceOrigin::Builtin) {
            return Ok(None);
        }

        let implementation = |origin: &'a SourceOrigin| match origin {
            SourceOrigin::LibraryImplementation(library) => Some(library.as_ref()),
            _ => None,
        };
        let is_owner = |library| reserved.is_none_or(|owners| owners.contains(&Some(library)));
        let entries = origins.entries.iter().filter_map(implementation);
        let routes = origins.routes.iter().filter_map(implementation);
        let has_implementation_entry = entries.clone().next().is_some();
        let has_implementation_route = routes.clone().next().is_some();
        let has_header_route = origins.has_header_route();
        let claimed = reserved.is_some() && routes.clone().any(is_owner);
        let needs_implementation_owner = has_implementation_entry
            || (has_implementation_route && (!has_header_route || claimed));

        if needs_implementation_owner {
            let mut candidates = if has_implementation_entry {
                entries
            } else {
                routes
            }
            .filter(|&library| is_owner(library));
            let owner = candidates.next().ok_or_else(opaque_error)?;
            if candidates.next().is_some() {
                return Err(location.error(format!(
                    "struct '{name}' has multiple possible library owners"
                )));
            }
            // Publishing an implementation layout takes a header route from its owner.
            let public = origins.routes.iter().any(|origin| {
                matches!(origin, SourceOrigin::LibraryHeader(library) if library.as_ref() == owner)
            });
            return Ok((!public).then_some(owner));
        }
        if reserved.is_some_and(|owners| {
            !origins.declaring_roles().iter().any(|origin| {
                matches!(origin, SourceOrigin::LibraryHeader(library) if owners.contains(&Some(library.as_ref())))
            })
        }) {
            return Err(opaque_error());
        }
        Ok(None)
    }

    pub(super) fn structure(
        &mut self,
        location: Location,
        name: &'a str,
        fields: &'a [Binding],
    ) -> Result<(), Diagnostic> {
        let private_to = self.private_struct_owner(name, location)?;
        if self.structures.contains_key(name) {
            return Err(location.error(format!("struct '{name}' is already defined")));
        }
        let mut names = HashSet::new();
        for field in fields {
            well_formed_type(&field.ty, false, field.location)?;
            self.require_layout(&field.ty, field.location)?;
            if !names.insert(&field.name) {
                return Err(field
                    .location
                    .error(format!("field '{}' is declared twice", field.name)));
            }
        }
        self.structures.insert(
            name,
            StructLayout {
                fields,
                source_id: location.source_id,
                private_to,
            },
        );
        Ok(())
    }

    pub(super) fn function(
        &mut self,
        function: &'a Function,
        ensured_parameters: Option<&HashSet<usize>>,
    ) -> Result<(), Diagnostic> {
        let mut variables = HashMap::new();
        for parameter in &function.parameters {
            self.declare(&mut variables, parameter, true)?;
        }
        if self.aliases.contains(function.name.as_str()) {
            return Err(function.location.error(format!(
                "function '{}' conflicts with a type",
                function.name
            )));
        }
        well_formed_type(&function.result, true, function.location)?;
        if function.result != Type::Void {
            small(&function.result, function.location)?;
        }

        if !function.native && self.format_forms.contains(function.name.as_str()) {
            return Err(function.location.error(format!(
                "'{}' is a reserved library format form",
                function.name
            )));
        }
        let signature = self
            .signatures
            .entry(&function.name)
            .or_insert_with(|| Signature {
                result: function.result.clone(),
                parameters: function
                    .parameters
                    .iter()
                    .map(|parameter| parameter.ty.clone())
                    .collect(),
                target: CallTarget::default(),
            });
        if signature.result != function.result
            || !signature
                .parameters
                .iter()
                .eq(function.parameters.iter().map(|parameter| &parameter.ty))
        {
            return Err(function
                .location
                .error(format!("inconsistent declaration of '{}'", function.name)));
        }

        if function.body.is_some() || function.native {
            if signature.target.defined() {
                return Err(function
                    .location
                    .error(format!("function '{}' is already defined", function.name)));
            }
            if function.native {
                signature.target.native = true;
            } else {
                signature.target.definition = Some(function);
            }
        }
        if !function.contracts.is_empty() {
            signature.target.annotations.push(function);
        }

        self.return_type = &function.result;
        self.contracts(
            &function.contracts,
            &variables,
            &[ContractKind::Requires, ContractKind::Ensures],
        )?;
        if let Some(body) = &function.body {
            self.protected.clear();
            if let Some(indices) = ensured_parameters {
                self.protected.extend(
                    indices
                        .iter()
                        .filter_map(|&index| function.parameters.get(index))
                        .map(|parameter| parameter.name.as_str()),
                );
            }
            let falls_through = self.block(body, &mut variables)?;
            if falls_through && function.result != Type::Void {
                return Err(function.location.error(format!(
                    "function '{}' can reach its end without returning",
                    function.name
                )));
            }
        }
        Ok(())
    }

    pub(super) fn contracts(
        &mut self,
        contracts: &'a [Contract],
        variables: &Variables<'a>,
        allowed: &[ContractKind],
    ) -> Result<(), Diagnostic> {
        for contract in contracts {
            if !allowed.contains(&contract.kind) {
                return Err(contract
                    .expression
                    .location
                    .error("contract annotation is not allowed here"));
            }
            self.annotation = Some(contract.kind);
            self.expect_expression(&contract.expression, &Type::Bool, variables)?;
        }
        self.annotation = None;
        Ok(())
    }
}
