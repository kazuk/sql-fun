use crate::{ast::event_trigger::EventTriggerFilter, sem::create_event_trigger::tags};

/// PostgreSQL event on which an event trigger is declared.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EventTriggerEvent {
    /// Start of an eligible DDL command.
    DdlCommandStart,
    /// End of an eligible DDL command.
    DdlCommandEnd,
    /// Removal of database objects during a command.
    SqlDrop,
    /// A command rewrites a table.
    TableRewrite,
    /// A database session starts.
    Login,
}

impl EventTriggerEvent {
    pub(super) fn resolve(name: &str, major: Option<u32>) -> Result<Self, String> {
        match name {
            "ddl_command_start" => Ok(Self::DdlCommandStart),
            "ddl_command_end" => Ok(Self::DdlCommandEnd),
            "sql_drop" => Ok(Self::SqlDrop),
            "table_rewrite" => Ok(Self::TableRewrite),
            "login" if major.is_some_and(|major| major >= 17) => Ok(Self::Login),
            _ => Err(format!("unrecognized event name {name:?}")),
        }
    }

    /// PostgreSQL spelling of the event name.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::DdlCommandStart => "ddl_command_start",
            Self::DdlCommandEnd => "ddl_command_end",
            Self::SqlDrop => "sql_drop",
            Self::TableRewrite => "table_rewrite",
            Self::Login => "login",
        }
    }

    pub(super) fn validate_tag_filter(
        self,
        filters: &[EventTriggerFilter],
        major: Option<u32>,
    ) -> Result<Option<&[String]>, String> {
        let mut tags = None;
        for filter in filters {
            let variable = filter.variable();
            if variable != "tag" {
                return Err(format!("unrecognized filter variable {variable:?}"));
            }
            if tags.replace(filter.values()).is_some() {
                return Err("filter variable TAG specified more than once".to_owned());
            }
        }
        let Some(tags) = tags else {
            return Ok(None);
        };
        if self == Self::Login {
            return Err("TAG filtering is unavailable for login".to_owned());
        }
        for tag in tags {
            if !self.allows_tag(tag, major) {
                return Err(format!(
                    "command tag {tag:?} is unavailable for {}",
                    self.name()
                ));
            }
        }
        Ok(Some(tags))
    }

    pub(super) fn allows_tag(self, tag: &str, major: Option<u32>) -> bool {
        let tag = tag.to_ascii_uppercase();
        match self {
            Self::DdlCommandStart | Self::DdlCommandEnd | Self::SqlDrop => {
                tags::ddl_tag_allowed(&tag, major)
            }
            Self::TableRewrite => tags::rewrite_tag_allowed(&tag),
            Self::Login => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::sem::EventTriggerEvent;

    #[rstest::rstest]
    #[case(15)]
    #[case(16)]
    #[case(17)]
    #[case(18)]
    #[case(19)]
    fn matches_every_postgres_command_tag_for_each_event(#[case] major: u32) {
        let events = [
            (EventTriggerEvent::DdlCommandStart, 1),
            (EventTriggerEvent::DdlCommandEnd, 1),
            (EventTriggerEvent::SqlDrop, 1),
            (EventTriggerEvent::TableRewrite, 2),
            (EventTriggerEvent::Login, 0),
        ];
        for (event, _) in events {
            let expected = if event == EventTriggerEvent::Login && major < 17 {
                None
            } else {
                Some(event)
            };
            assert_eq!(
                EventTriggerEvent::resolve(event.name(), Some(major)).ok(),
                expected
            );
            assert!(!event.allows_tag("NOT A COMMAND", Some(major)));
        }
        for row in include_str!("command-tag-eligibility.tsv").lines() {
            if row.starts_with('#') {
                continue;
            }
            let (tag, versions) = row.split_once('\t').expect("tag and version columns");
            let flag = versions
                .split('\t')
                .nth((major - 15) as usize)
                .expect("version column");
            let flags: u8 = if flag == "-" {
                0
            } else {
                flag.parse().expect("command tag flags")
            };
            for (event, bit) in events {
                let accepted = flags & bit != 0;
                assert_eq!(
                    event.allows_tag(tag, Some(major)),
                    accepted,
                    "{} on PostgreSQL {major}: {tag}",
                    event.name(),
                );
            }
        }
    }
}
