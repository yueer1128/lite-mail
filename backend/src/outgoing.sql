CREATE TABLE threading(
 message INTEGER PRIMARY KEY REFERENCES messages ON DELETE CASCADE,
 headers TEXT NOT NULL);
CREATE TABLE drafts(
 id INTEGER PRIMARY KEY AUTOINCREMENT,
 account INTEGER NOT NULL REFERENCES accounts ON DELETE CASCADE,
 revision INTEGER NOT NULL,
 content TEXT NOT NULL);
CREATE INDEX draft_account ON drafts(account,id);
CREATE TABLE draft_files(
 draft INTEGER NOT NULL REFERENCES drafts ON DELETE CASCADE,
 position INTEGER NOT NULL, name TEXT NOT NULL, data BLOB NOT NULL,
 PRIMARY KEY(draft,position));
CREATE TABLE outbox(
 operation TEXT PRIMARY KEY NOT NULL,
 account INTEGER NOT NULL REFERENCES accounts ON DELETE CASCADE,
 draft INTEGER NOT NULL, revision INTEGER NOT NULL,
 sender TEXT NOT NULL, message_id TEXT NOT NULL UNIQUE,
 wire BLOB NOT NULL, recipients TEXT NOT NULL,
 state TEXT NOT NULL CHECK(state IN ('sending','accepted','failed','unknown')),
 stage TEXT NOT NULL DEFAULT '"prepared"', error TEXT, UNIQUE(draft,revision));
PRAGMA user_version=3;
