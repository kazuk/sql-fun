use crate::ast::{
    CreateTrigger, TriggerBody, TriggerConstraint, TriggerEvent, TriggerFunction,
    TriggerGranularity, TriggerTiming, TriggerTransition,
    deparse::{DeparseError, SqlEmit, SqlWriter},
};

impl SqlEmit for CreateTrigger {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        if !writer.is_postgres() {
            return writer.unsupported("CREATE TRIGGER");
        }
        let (Some(timing), Some(granularity), TriggerBody::Function(function)) =
            (self.timing, self.granularity, &self.body)
        else {
            return writer.invalid(
                "CREATE TRIGGER",
                "missing PostgreSQL timing, granularity, or function",
            );
        };
        if self.temporary || self.if_not_exists || self.events.is_empty() {
            return writer.invalid(
                "CREATE TRIGGER",
                "invalid PostgreSQL creation flags or empty events",
            );
        }

        writer.sql("CREATE ");
        if self.replace {
            writer.sql("OR REPLACE ");
        }
        if self.constraint.is_some() {
            writer.sql("CONSTRAINT ");
        }
        writer.sql("TRIGGER ");
        self.name.emit(writer)?;
        writer.sql(match timing {
            TriggerTiming::Before => " BEFORE ",
            TriggerTiming::After => " AFTER ",
            TriggerTiming::InsteadOf => " INSTEAD OF ",
        });
        writer.list(&self.events, " OR ")?;
        writer.sql(" ON ");
        self.relation.name.emit(writer)?;
        if let Some(constraint) = &self.constraint {
            constraint.emit(writer)?;
        }
        if !self.transitions.is_empty() {
            writer.sql(" REFERENCING ");
            writer.list(&self.transitions, " ")?;
        }
        writer.sql(match granularity {
            TriggerGranularity::Row => " FOR EACH ROW",
            TriggerGranularity::Statement => " FOR EACH STATEMENT",
        });
        if let Some(predicate) = &self.predicate {
            writer.sql(" WHEN (");
            predicate.emit(writer)?;
            writer.sql(")");
        }
        function.emit(writer)
    }
}

#[cfg(test)]
mod tests {
    use crate::test_helpers::assert_postgres_structure;

    #[rstest::rstest]
    #[case::function_arguments(
        r#"CREATE OR REPLACE TRIGGER "T" BEFORE UPDATE OF "Value", other OR INSERT
           ON "Schema"."Items" FOR EACH ROW WHEN (NEW."Value" > 0)
           EXECUTE PROCEDURE "Fns"."Run"('', 'a''b', E'a\\b', 42, identifier)"#
    )]
    #[case::constraint(
        r#"CREATE CONSTRAINT TRIGGER t AFTER DELETE ON public.items FROM public.parent
           DEFERRABLE INITIALLY DEFERRED FOR EACH ROW WHEN (OLD.id IS NOT NULL)
           EXECUTE FUNCTION public.run()"#
    )]
    #[case::transition_tables(
        r#"CREATE TRIGGER t AFTER UPDATE ON items
           REFERENCING OLD TABLE AS "Before" NEW TABLE AS "After" EXECUTE FUNCTION run()"#
    )]
    #[case::statement("CREATE TRIGGER t BEFORE TRUNCATE ON items EXECUTE FUNCTION run()")]
    #[case::instead_of(
        "CREATE TRIGGER t INSTEAD OF INSERT ON items FOR EACH ROW EXECUTE FUNCTION run()"
    )]
    fn postgres_trigger_survives_emission(#[case] sql: &str) {
        assert_postgres_structure(sql);
    }
}

impl SqlEmit for TriggerEvent {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        writer.sql(match self {
            Self::Insert => "INSERT",
            Self::Delete => "DELETE",
            Self::Update(_) => "UPDATE",
            Self::Truncate => "TRUNCATE",
        });
        if let Self::Update(columns) = self
            && !columns.is_empty()
        {
            writer.sql(" OF ");
            writer.names(columns, ", ")?;
        }
        Ok(())
    }
}

impl SqlEmit for TriggerConstraint {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        if let Some(relation) = &self.relation {
            writer.sql(" FROM ");
            relation.name.emit(writer)?;
        }
        if self.deferrable {
            writer.sql(" DEFERRABLE");
        }
        if self.initially_deferred {
            writer.sql(" INITIALLY DEFERRED");
        }
        Ok(())
    }
}

impl SqlEmit for TriggerTransition {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        writer.sql(if self.new { "NEW" } else { "OLD" });
        writer.sql(if self.table { " TABLE AS " } else { " ROW AS " });
        writer.ident(&self.name)
    }
}

impl SqlEmit for TriggerFunction {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        writer.sql(" EXECUTE FUNCTION ");
        self.name.emit(writer)?;
        writer.sql("(");
        for (index, argument) in self.arguments.iter().enumerate() {
            if index != 0 {
                writer.sql(", ");
            }
            writer.string(argument)?;
        }
        writer.sql(")");
        Ok(())
    }
}
