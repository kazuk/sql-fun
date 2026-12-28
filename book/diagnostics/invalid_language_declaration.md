# invalid_language_declaration

Schema analysis could not apply a PostgreSQL `CREATE LANGUAGE` declaration.
If the language already exists, use `CREATE OR REPLACE LANGUAGE` to replace its
definition intentionally.

[CREATE LANGUAGE reference](../sql-analysis/statements/create-language.md)
