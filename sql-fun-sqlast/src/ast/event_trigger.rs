use crate::{
    ast::{
        Name,
        deparse::{DeparseError, SqlEmit, SqlWriter},
        postgres::required,
    },
    error::AnalysisError,
    syn::{self, ListOpt, Opt},
};

#[derive(Clone, Debug)]
pub(crate) struct EventTrigger {
    name: String,
    event: String,
    filters: Vec<(String, Vec<String>)>,
    function: Name,
}

impl EventTrigger {
    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    pub(crate) fn event(&self) -> &str {
        &self.event
    }

    pub(crate) fn filters(&self) -> &[(String, Vec<String>)] {
        &self.filters
    }

    pub(crate) const fn function(&self) -> &Name {
        &self.function
    }
}

impl TryFrom<&syn::CreateEventTrigStmt> for EventTrigger {
    type Error = AnalysisError;

    fn try_from(value: &syn::CreateEventTrigStmt) -> Result<Self, Self::Error> {
        let filters = value
            .get_whenclause()
            .as_inner()
            .unwrap_or_default()
            .into_iter()
            .map(|node| {
                let filter = required(node.as_def_elem().as_inner(), "event trigger filter")?;
                let list = required(filter.get_arg().as_list().as_inner(), "event trigger tags")?;
                let tags = list
                    .get_items()
                    .as_inner()
                    .unwrap_or_default()
                    .into_iter()
                    .map(|tag| required(tag.as_string().get_sval(), "event trigger tag"))
                    .collect::<Result<_, _>>()?;
                Ok((filter.get_defname(), tags))
            })
            .collect::<Result<_, AnalysisError>>()?;
        Ok(Self {
            name: value.get_trigname(),
            event: value.get_eventname(),
            filters,
            function: Name::try_from(value.get_funcname())?,
        })
    }
}

impl SqlEmit for EventTrigger {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        writer.sql("CREATE EVENT TRIGGER ");
        writer.ident(&self.name)?;
        writer.sql(" ON ");
        writer.ident(&self.event)?;
        for (index, (variable, tags)) in self.filters.iter().enumerate() {
            writer.sql(if index == 0 { " WHEN " } else { " AND " });
            writer.ident(variable)?;
            writer.sql(" IN (");
            for (index, tag) in tags.iter().enumerate() {
                if index != 0 {
                    writer.sql(", ");
                }
                writer.string(tag)?;
            }
            writer.sql(")");
        }
        writer.sql(" EXECUTE FUNCTION ");
        writer.names(self.function.parts(), ".")?;
        writer.sql("()");
        Ok(())
    }
}
