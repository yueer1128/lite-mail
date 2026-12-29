use super::*;
impl Store {
    pub(super) fn trim_cache(db: &Connection, account: i64) -> Result<usize> {
        let cap: Option<u64> = db
            .query_row(
                "SELECT mib FROM cache_policy WHERE account=?",
                [account],
                |r| r.get(0),
            )
            .optional()?;
        let Some(mib) = cap else { return Ok(0) };
        let bytes:u64=db.query_row("SELECT coalesce(sum(u.bytes),0) FROM body_usage u JOIN messages m ON m.id=u.message WHERE m.account=?",[account],|r|r.get(0))?;
        if bytes <= mib * 1024 * 1024 {
            return Ok(0);
        }
        Ok(db.execute(
            "WITH ranked AS MATERIALIZED (
              SELECT u.message,sum(u.bytes) OVER(ORDER BY u.seq DESC) AS total
              FROM body_usage u JOIN messages m ON m.id=u.message WHERE m.account=?)
              DELETE FROM bodies WHERE message IN (SELECT message FROM ranked WHERE total>?)",
            params![account, mib * 1024 * 1024],
        )?)
    }
    pub fn cache_limit(&self, account: i64, version: i64, mib: u32) -> Result<usize> {
        if !matches!(mib, 0 | 64 | 256 | 1024 | 4096) {
            return Err(Error::Invalid);
        }
        let mut db = self.lock()?;
        let tx = db.transaction()?;
        if Self::config(&tx, account)?.1 != version {
            return Err(Error::AccountChanged);
        }
        if mib == 0 {
            tx.execute("DELETE FROM cache_policy WHERE account=?", [account])?;
        } else {
            tx.execute(
                "INSERT OR REPLACE INTO cache_policy VALUES(?,?)",
                params![account, mib],
            )?;
        }
        let n = Self::trim_cache(&tx, account)?;
        tx.commit()?;
        Ok(n)
    }
}
