use super::*;

impl Server {
    async fn sending(&self, f: &Temp) -> (Backend, i64) {
        let app = Backend::new(f.db(), self.tls.clone());
        let mut c = config(1);
        c.imap_port = self.listener.local_addr().unwrap().port();
        c.smtp_host = c.imap_host.clone();
        c.smtp_port = c.imap_port;
        let account = app.save_account(c, "dummy".into()).await.unwrap();
        (app, account)
    }
    async fn smtp(&self, final_reply: Option<&str>) -> Vec<u8> {
        let mut io = BufReader::new(
            self.accept
                .accept(self.listener.accept().await.unwrap().0)
                .await
                .unwrap(),
        );
        io.write_all(b"220 localhost ESMTP\r\n").await.unwrap();
        let mut data = vec![];
        loop {
            let mut line = String::new();
            assert_ne!(io.read_line(&mut line).await.unwrap(), 0);
            let response = match line.split_whitespace().next().unwrap() {
                "EHLO" => "250-localhost\r\n250-8BITMIME\r\n250 AUTH PLAIN\r\n",
                "AUTH" => "235 ok\r\n",
                "MAIL" => {
                    assert!(line.starts_with("MAIL FROM:<a1@example.test>"));
                    "250 ok\r\n"
                }
                "RCPT" if line.contains("bad@example.test") => "550 no\r\n",
                "RCPT" => "250 ok\r\n",
                "DATA" => {
                    io.write_all(b"354 go\r\n").await.unwrap();
                    loop {
                        let mut buf = vec![];
                        assert_ne!(io.read_until(b'\n', &mut buf).await.unwrap(), 0);
                        if buf == b".\r\n" {
                            break;
                        }
                        data.extend_from_slice(if buf.starts_with(b"..") {
                            &buf[1..]
                        } else {
                            &buf
                        });
                    }
                    if let Some(reply) = final_reply {
                        io.write_all(reply.as_bytes()).await.unwrap()
                    }
                    return data;
                }
                _ => panic!("unexpected SMTP command"),
            };
            io.write_all(response.as_bytes()).await.unwrap();
        }
    }
}
fn draft() -> Draft {
    let mut d = Draft::new();
    d.to.push("test@example.test".into());
    d.subject = "测试".into();
    d.text = "邮件正文\n.\n.end".into();
    d.files.push(DraftFile {
        name: "sample.bin".into(),
        bytes: vec![0, 255, 1, 2],
    });
    d
}
#[tokio::test]
async fn receive_reply_and_partial_acceptance() {
    let scenario = async {
        let f = Temp::new();
        let s = Server::new().await;
        let (app, a) = s.sending(&f).await;
        let b = save(&app.0.store, config(2));
        tokio::join!(s.serve(false), app.refresh(a, "INBOX"))
            .1
            .unwrap();
        let mid = app.list_messages(Some(a), "INBOX", None).await.unwrap()[0].id;
        assert!(matches!(app.reply(b, mid).await, Err(Error::Stale)));
        let raw = "From: author@example.test\r\nReply-To: reply@example.test\r\nTo: A1@example.test, team@example.test\r\nCc: TEAM@example.test, other@example.test, reply@example.test\r\nBcc: hidden@example.test\r\nMessage-ID: <parent@example.test>\r\nReferences: <old@example.test>\r\nContent-Type: text/plain\r\n\r\noriginal";
        let (header, text) = raw.split_once("\r\n\r\n").unwrap();
        let meta = plain_meta(&format!("{header}\r\n\r\n"), text);
        let reply = section_reply(159, "1", text);
        let mut d = s
            .exchange(
                &[
                    ("EXAMINE \"INBOX\"", SELECT),
                    ("UID FETCH 159 (UID BODYSTRUCTURE BODY.PEEK[HEADER])", &meta),
                    ("UID FETCH 159 (UID BODY.PEEK[1])", &reply),
                ],
                app.reply(a, mid),
            )
            .await
            .unwrap();
        assert_eq!(d.to, ["reply@example.test"]);
        let all = app.reply_all(a, mid).await.unwrap();
        assert_eq!(all.to, ["reply@example.test", "team@example.test"]);
        assert_eq!(all.cc, ["other@example.test"]);
        assert!(all.bcc.is_empty());
        assert!(matches!(app.reply_all(b, mid).await, Err(Error::Stale)));
        assert!(d.text.contains("> original"));
        let fw = app.forward(a, mid).await.unwrap();
        assert!(
            fw.to.is_empty()
                && fw.cc.is_empty()
                && fw.bcc.is_empty()
                && !fw.text.contains("hidden@")
        );
        assert_eq!(app.save_draft(b, None, fw).await, Err(Error::DraftConflict));
        d.cc.push("bad@example.test".into());
        d.bcc.push("blind@example.test".into());
        d.files = draft().files;
        let key = app.save_draft(a, None, d).await.unwrap();
        let op = app.new_operation().await.unwrap();
        let (wire, first, second) = tokio::join!(
            s.smtp(Some("250 received\r\n")),
            app.submit_draft(key, op.clone()),
            app.submit_draft(key, op.clone())
        );
        let reports = [first.unwrap(), second.unwrap()];
        assert!(reports.iter().any(|r| r.state == SendState::Accepted));
        let report = app.send_status(a, op.clone()).await.unwrap();
        assert_eq!(
            report
                .recipients
                .iter()
                .map(|r| r.delivery)
                .collect::<Vec<_>>(),
            [Delivery::Accepted, Delivery::Rejected, Delivery::Accepted]
        );
        assert_eq!(report.recipients[1].smtp_code, Some(550));
        let email = mail_parser::MessageParser::default().parse(&wire).unwrap();
        assert_eq!(email.attachment(0).unwrap().contents(), [0, 255, 1, 2]);
        assert_eq!(
            email.message_id().unwrap(),
            report.message_id.trim_matches(['<', '>'])
        );
        let wire = String::from_utf8(wire).unwrap();
        assert!(wire.contains("In-Reply-To: <parent@example.test>"));
        assert!(wire.contains("References: <old@example.test> <parent@example.test>"));
        assert!(!wire.contains("blind@example.test") && !wire.contains("hidden@example.test"));
        assert_eq!(
            app.0.store.claim_sent_copy(b, op.clone()),
            Err(Error::Stale)
        );
        let copy = app.0.store.claim_sent_copy(a, op.clone()).unwrap();
        assert!(!copy.is_empty());
        assert_eq!(
            app.0.store.claim_sent_copy(a, op.clone()),
            Err(Error::Blocked)
        );
        assert!(app.send_status(b, op).await.is_err());
        assert_eq!(
            app.submit_draft(key, "again".into()).await.unwrap().state,
            SendState::Accepted
        );
        assert!(app.list_drafts(a).await.unwrap().is_empty());
        assert!(
            tokio::time::timeout(Duration::from_millis(100), s.listener.accept())
                .await
                .is_err()
        );
    };
    tokio::time::timeout(Duration::from_secs(8), scenario)
        .await
        .unwrap()
}
#[tokio::test]
async fn disconnect_after_data_and_crash_recovery() {
    tokio::time::timeout(Duration::from_secs(8), async {
        let f = Temp::new();
        let s = Server::new().await;
        let (app, a) = s.sending(&f).await;
        let key = app.save_draft(a, None, draft()).await.unwrap();
        let (bytes, r) = tokio::join!(s.smtp(None), app.submit_draft(key, "lost".into()));
        let r = r.unwrap();
        assert!(!bytes.is_empty());
        assert_eq!(r.state, SendState::Unknown);
        assert_eq!(r.stage, SendStage::Confirmation);
        assert_eq!(r.error.as_deref(), Some("SEND_UNKNOWN"));
        assert_eq!(r.recipients[0].delivery, Delivery::Unknown);
        assert_eq!(
            app.save_draft(a, Some(key), draft()).await,
            Err(Error::DraftConflict)
        );
        let other = app.save_draft(a, None, draft()).await.unwrap();
        // Simulate process termination just after the durable sending transaction.
        assert!(matches!(
            app.0.store.prepare_send(other, "crash".into()),
            Ok(Prepared::New(_))
        ));
        app.shutdown().await;
        drop(app);
        let app = Backend::new(f.db(), s.tls.clone());
        let all = app.list_submissions(a).await.unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].stage, SendStage::Recovery);
        assert_eq!(all[0].state, SendState::Failed);
        assert_eq!(all[1].state, SendState::Unknown);
        for (k, op) in [(key, "lost"), (key, "different"), (other, "crash")] {
            assert_eq!(
                app.submit_draft(k, op.into()).await.unwrap().state,
                if k == other {
                    SendState::Failed
                } else {
                    SendState::Unknown
                }
            );
        }
        assert!(
            tokio::time::timeout(Duration::from_millis(100), s.listener.accept())
                .await
                .is_err()
        );
    })
    .await
    .unwrap()
}
#[tokio::test]
async fn rejection_and_revision_guards() {
    tokio::time::timeout(Duration::from_secs(8), async {
        let f = Temp::new();
        let s = Server::new().await;
        let (app, a) = s.sending(&f).await;
        let mut invalid = draft();
        invalid.subject = "ok\r\nBcc: x@example.test".into();
        assert_eq!(app.save_draft(a, None, invalid).await, Err(Error::Invalid));
        let mut invalid = draft();
        invalid.to = vec!["not an address".into()];
        let key = app.save_draft(a, None, invalid).await.unwrap();
        assert!(matches!(
            app.submit_draft(key, "invalid".into()).await,
            Err(Error::Invalid)
        ));
        let k = app.save_draft(a, Some(key), draft()).await.unwrap();
        assert_eq!(
            app.save_draft(a, Some(key), draft()).await,
            Err(Error::DraftConflict)
        );
        assert!(
            app.submit_draft(
                DraftKey {
                    account: a + 1,
                    ..k
                },
                "wrong".into()
            )
            .await
            .is_err()
        );
        let (_, r) = tokio::join!(
            s.smtp(Some("550 refused\r\n")),
            app.submit_draft(k, "reject".into())
        );
        let report = r.unwrap();
        assert_eq!(report.state, SendState::Failed);
        assert_eq!(report.error.as_deref(), Some("SEND_REJECTED"));
        assert_eq!(app.remove_account(a).await, Err(Error::DraftsPresent));
        app.shutdown().await;
        drop(app);
        let app = Backend::new(f.db(), s.tls.clone());
        let d = app.get_draft(k).await.unwrap();
        assert_eq!(d.files[0].bytes, [0, 255, 1, 2]);
        assert_eq!(d.text, draft().text);
        let latest = app.save_draft(a, Some(k), d).await.unwrap();
        assert_eq!(
            app.remove_with_drafts(a, vec![k]).await,
            Err(Error::DraftsPresent)
        );
        app.remove_with_drafts(a, vec![latest]).await.unwrap();
        assert!(app.list_submissions(a).await.unwrap().is_empty());
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn cancel_refresh_keeps_submission_until_shutdown() {
    tokio::time::timeout(Duration::from_secs(6), async {
        let f = Temp::new();
        let server = Server::new().await;
        let (app, a) = server.sending(&f).await;
        let key = app.save_draft(a, None, draft()).await.unwrap();
        let op = app.new_operation().await.unwrap();
        let control = async {
            let (_stream, _) = server.listener.accept().await.unwrap();
            app.cancel_refresh(a).await;
            let report = app.send_status(a, op.clone()).await.unwrap();
            assert_eq!(report.state, SendState::Sending);
            assert_eq!(
                app.save_draft(a, Some(key), draft()).await,
                Err(Error::DraftConflict)
            );
            app.shutdown().await;
        };
        let ((), r) = tokio::join!(control, app.submit_draft(key, op.clone()));
        let r = r.unwrap();
        assert_eq!(r.state, SendState::Failed);
        assert_eq!(r.error.as_deref(), Some("CANCELLED"));
        assert_eq!(r.recipients[0].delivery, Delivery::NotSent);
        assert_eq!(
            app.send_status(a, op).await.unwrap().state,
            SendState::Failed
        );
    })
    .await
    .unwrap()
}

#[cfg(windows)]
#[test]
fn outgoing_payloads_are_protected_and_readable_after_restart() {
    let temp = Temp::new();
    let db = temp.db();
    let account = save(&db, config(1));
    let mut mail = draft();
    mail.text = "private fixture for DPAPI".into();
    let key = db.save_draft(account, None, mail.clone()).unwrap();
    let reader = rusqlite::Connection::open(&temp.0).unwrap();
    let (content, attachment): (Vec<u8>, Vec<u8>) = reader
        .query_row(
            "SELECT content,data FROM drafts JOIN draft_files ON draft=id WHERE id=?",
            [key.id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert!(
        !content
            .windows(mail.text.len())
            .any(|w| w == mail.text.as_bytes())
    );
    assert_ne!(attachment, mail.files[0].bytes);
    drop(db);
    let reopened = temp.db();
    let loaded = reopened.draft(key).unwrap();
    assert_eq!(loaded.text, mail.text);
    assert_eq!(loaded.files[0].bytes, mail.files[0].bytes);
}
