//! Host-only, read-only migration boundary for pre-blind databases.
//! An old procedure, vote, or approval must never enter the new activation path.
use super::*;

impl Core {
    /// Read the next page of original observations in ascending sequence order.
    /// No legacy observations are automatically treated as verified evidence.
    pub fn legacy_observations(
        path: &Path,
        expected: &Scope,
        after: i64,
        limit: u8,
    ) -> Result<Vec<(i64, Observation)>> {
        ensure!(after >= 0 && (1..=50).contains(&limit), "invalid page");
        let mut db = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON;")?;
        let tx = db.transaction()?;
        let format: i64 = tx.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        ensure!(matches!(format, 1 | 2), "expected DB 1 or 2");
        let (scope, principles): (String, String) =
            tx.query_row("SELECT scope,roots FROM identity WHERE id=1", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?;
        ensure!(
            from_str::<Scope>(&scope)? == *expected && from_str::<Value>(&principles)? == roots(),
            "legacy identity mismatch"
        );
        let mut query =
            tx.prepare("SELECT seq,body FROM observations WHERE seq>? ORDER BY seq LIMIT ?")?;
        let mut rows = query.query(params![after, limit])?;
        let mut page = vec![];
        while let Some(row) = rows.next()? {
            page.push((row.get(0)?, from_str(&row.get::<_, String>(1)?)?));
        }
        Ok(page)
    }
}
