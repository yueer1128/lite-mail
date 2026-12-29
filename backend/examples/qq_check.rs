use lite_mail::verify_qq;
use std::io::{self, IsTerminal};
use std::process::ExitCode;
use zeroize::Zeroizing;

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let input = io::stdin();
    let mut address = String::new();
    let mut code = Zeroizing::new(String::new());
    if input.is_terminal()
        || input.read_line(&mut address).is_err()
        || input.read_line(&mut code).is_err()
    {
        return ExitCode::from(1);
    }
    let len = code.trim_end_matches(['\r', '\n']).len();
    code.truncate(len);
    match verify_qq(address.trim().into(), code).await {
        Err(e) => {
            println!("IMAP: {} / SMTP: SKIPPED", e.code());
            ExitCode::from(2)
        }
        Ok(Err(e)) => {
            println!("IMAP: OK / SMTP: {}", e.code());
            ExitCode::from(3)
        }
        Ok(Ok(())) => {
            println!("IMAP: OK / SMTP: OK");
            ExitCode::SUCCESS
        }
    }
}
