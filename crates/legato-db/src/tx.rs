use rusqlite::Connection;

use crate::error::DbResult;

/// Run `f` inside an `IMMEDIATE` SQLite transaction on `conn`, committing on `Ok`
/// and issuing `ROLLBACK` on `Err`.
pub(crate) fn tx_immediate<F, T>(conn: &Connection, f: F) -> DbResult<T>
where
    F: FnOnce(&Connection) -> DbResult<T>,
{
    conn.execute("BEGIN IMMEDIATE", [])?;
    match f(conn) {
        Ok(val) => {
            conn.execute("COMMIT", [])?;
            Ok(val)
        }
        Err(err) => {
            let _ = conn.execute("ROLLBACK", []);
            Err(err)
        }
    }
}
