use super::*;
use email::{
    account::config::passwd::PasswordConfig,
    backend::context::BackendContextBuilder,
    envelope::{
        Id,
        list::{ListEnvelopes, ListEnvelopesOptions, imap::ListImapEnvelopes},
    },
    imap::{
        ImapContextBuilder,
        config::{ImapAuthConfig, ImapConfig},
    },
    message::peek::{PeekMessages, imap::PeekImapMessages},
    smtp::{
        SmtpContextBuilder,
        config::{SmtpAuthConfig, SmtpConfig},
    },
    tls::{Encryption, Tls},
};

fn password() -> PasswordConfig {
    PasswordConfig(secret::Secret::new_raw("dummy"))
}

#[tokio::test]
async fn page_then_peek() {
    let lab = Lab::new("127.0.0.1").await;
    let server = lab.serve(false);
    let path = std::env::temp_dir().join(format!(
        "lite-mail-{}-{}.pem",
        std::process::id(),
        lab.addr.port()
    ));
    std::fs::write(&path, lab.cert.pem()).unwrap();
    let config = ImapConfig {
        host: "127.0.0.1".into(),
        port: lab.addr.port(),
        login: "fixture".into(),
        auth: ImapAuthConfig::Password(password()),
        encryption: Some(Encryption::Tls(Tls {
            provider: None,
            cert: Some(path.clone()),
        })),
        ..Default::default()
    };
    let result = timeout(
        LIMIT,
        ImapContextBuilder::new(Default::default(), Arc::new(config))
            .with_pool_size(1)
            .build(),
    )
    .await;
    std::fs::remove_file(path).unwrap();
    let ctx = result.unwrap().unwrap();
    timeout(LIMIT, async {
        let rows = ListImapEnvelopes::new(&ctx)
            .list_envelopes(
                "INBOX",
                ListEnvelopesOptions {
                    page: 0,
                    page_size: 1,
                    query: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, "42");
        assert_eq!(rows[0].subject, "probe");
        let msgs = PeekImapMessages::new(&ctx)
            .peek_messages("INBOX", &Id::single(&rows[0].id))
            .await
            .unwrap();
        assert_eq!(msgs.first().unwrap().raw().unwrap(), MAIL.as_bytes());
    })
    .await
    .unwrap();
    drop(ctx);
    let events = server.await.unwrap();
    assert_eq!(&events[..2], ["AUTH", "SELECT"]);
    // A singleton sequence may be serialized as either 3 or 3:3.
    assert!(
        events[2].starts_with("FETCH 3 ") || events[2].starts_with("FETCH 3:3 "),
        "unexpected page request: {events:?}"
    );
    assert_eq!(&events[3..], ["SELECT", "PEEK"]);
}

#[tokio::test]
async fn smtp_rejects_private_root() {
    let lab = Lab::new("127.0.0.1").await;
    let config = SmtpConfig {
        host: "127.0.0.1".into(),
        port: lab.addr.port(),
        login: "fixture".into(),
        auth: SmtpAuthConfig::Password(password()),
        encryption: Some(Encryption::Tls(Tls {
            provider: None,
            cert: None,
        })),
    };
    let builder = SmtpContextBuilder::new(Default::default(), Arc::new(config));
    let (result, ()) = timeout(LIMIT, async {
        tokio::join!(builder.build(), lab.reject_handshake())
    })
    .await
    .unwrap();
    assert!(result.is_err());
}
