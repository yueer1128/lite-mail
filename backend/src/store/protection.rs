use super::*;

#[cfg(windows)]
pub(super) fn transform(data: &[u8], protect: bool) -> Result<Vec<u8>> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        },
    };
    use zeroize::Zeroize;
    let input = CRYPT_INTEGER_BLOB {
        cbData: data.len().try_into().map_err(|_| Error::Limit)?,
        pbData: data.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: DPAPI borrows input only during the call. The returned buffer
    // is privately owned until wiped and released with LocalFree.
    unsafe {
        let ok = if protect {
            CryptProtectData(
                &input,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 || output.pbData.is_null() {
            return Err(Error::Vault);
        }
        let bytes = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
        let result = bytes.to_vec();
        bytes.zeroize();
        LocalFree(output.pbData.cast());
        Ok(result)
    }
}
#[cfg(all(not(windows), test))]
pub(super) fn transform(data: &[u8], _: bool) -> Result<Vec<u8>> {
    Ok(data.to_vec())
}
#[cfg(all(not(windows), not(test)))]
pub(super) fn transform(_: &[u8], _: bool) -> Result<Vec<u8>> {
    Err(Error::Unsupported)
}

pub(super) fn migrate(tx: &Connection) -> Result<()> {
    // Upgrade one payload at a time inside the schema transaction.
    for (table, column) in [
        ("drafts", "content"),
        ("draft_files", "data"),
        ("outbox", "wire"),
    ] {
        let mut select = tx.prepare(&format!(
            "SELECT rowid,CAST({column} AS BLOB) FROM {table} WHERE rowid>? ORDER BY rowid LIMIT 1"
        ))?;
        let mut update = tx.prepare(&format!("UPDATE {table} SET {column}=? WHERE rowid=?"))?;
        let mut cursor = i64::MIN;
        while let Some((id, data)) = select
            .query_row([cursor], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?))
            })
            .optional()?
        {
            let data = Zeroizing::new(data);
            update.execute(params![transform(&data, true)?, id])?;
            cursor = id;
        }
    }
    Ok(())
}
pub(super) fn draft(data: Vec<u8>) -> Result<Draft> {
    let plain = Zeroizing::new(transform(&data, false)?);
    serde_json::from_slice(&plain).map_err(|_| Error::Storage)
}
