CREATE VIRTUAL TABLE body_fts USING fts5(
    plain, content='bodies', content_rowid='message', tokenize='trigram'
);
INSERT INTO body_fts(body_fts) VALUES('rebuild');
CREATE TRIGGER body_fts_insert AFTER INSERT ON bodies BEGIN
    INSERT INTO body_fts(rowid,plain) VALUES(new.message,new.plain);
END;
CREATE TRIGGER body_fts_delete AFTER DELETE ON bodies BEGIN
    INSERT INTO body_fts(body_fts,rowid,plain) VALUES('delete',old.message,old.plain);
END;
CREATE TRIGGER body_fts_update AFTER UPDATE ON bodies BEGIN
    INSERT INTO body_fts(body_fts,rowid,plain) VALUES('delete',old.message,old.plain);
    INSERT INTO body_fts(rowid,plain) VALUES(new.message,new.plain);
END;
PRAGMA user_version=6;
