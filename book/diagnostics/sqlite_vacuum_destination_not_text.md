# sqlite_vacuum_destination_not_text

The destination expression in SQLite `VACUUM INTO` is statically known
to return a non-text value. Supply a text filename such as `'copy.db'`, or
bind a text value to a filename parameter.
