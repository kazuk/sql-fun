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
    filters: Vec<EventTriggerFilter>,
    function: Name,
}

impl EventTrigger {
    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    pub(crate) fn event(&self) -> &str {
        &self.event
    }

    pub(crate) fn filters(&self) -> &[EventTriggerFilter] {
        &self.filters
    }

    pub(crate) const fn function(&self) -> &Name {
        &self.function
    }
}

#[derive(Clone, Debug)]
pub(crate) struct EventTriggerFilter {
    variable: String,
    values: Vec<String>,
}

impl EventTriggerFilter {
    pub(crate) fn variable(&self) -> &str {
        &self.variable
    }

    pub(crate) fn values(&self) -> &[String] {
        &self.values
    }
}

impl TryFrom<&syn::Node> for EventTriggerFilter {
    type Error = AnalysisError;

    fn try_from(node: &syn::Node) -> Result<Self, Self::Error> {
        let filter = required(node.as_def_elem().as_inner(), "event trigger filter")?;
        let list = required(filter.get_arg().as_list().as_inner(), "event trigger tags")?;
        let values = list
            .get_items()
            .as_inner()
            .unwrap_or_default()
            .into_iter()
            .map(|tag| required(tag.as_string().get_sval(), "event trigger tag"))
            .collect::<Result<_, _>>()?;
        Ok(Self {
            variable: filter.get_defname(),
            values,
        })
    }
}

impl TryFrom<&syn::CreateEventTrigStmt> for EventTrigger {
    type Error = AnalysisError;

    fn try_from(value: &syn::CreateEventTrigStmt) -> Result<Self, Self::Error> {
        let filters = value
            .get_whenclause()
            .as_inner()
            .unwrap_or_default()
            .iter()
            .map(EventTriggerFilter::try_from)
            .collect::<Result<_, _>>()?;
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
        for (index, filter) in self.filters.iter().enumerate() {
            writer.sql(if index == 0 { " WHEN " } else { " AND " });
            writer.ident(filter.variable())?;
            writer.sql(" IN (");
            for (index, tag) in filter.values().iter().enumerate() {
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
