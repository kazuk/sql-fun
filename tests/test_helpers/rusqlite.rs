pub(super) fn parenthesized_alias_database() -> Result<::rusqlite::Connection, ::rusqlite::Error> {
    let database = ::rusqlite::Connection::open_in_memory()?;
    database.execute_batch(
        "create table a(id integer not null, ax integer not null);
         create table b(id text not null, bx text not null);
         create table c(id text not null, cx text not null);
         insert into a values(1, 7);
         insert into b values('1', 'right');
         insert into c values('1', 'third');",
    )?;
    Ok(database)
}
