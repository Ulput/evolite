//! The offline real-core credit demo, driven through the ordinary Send and History screens.

use super::*;
use evolite_api::{ActivityKind, Proof};

// DIP-0018 testnet P2PKH test vector from the pinned SDK.
const PAYEE: &str = "tdash1krma5z3ttj75la4m93xcndna9ullamq9y5fzq2j7";
// Two valid testnet P2PKH addresses: the rows of a payment to several.
const MANY_A: &str = "yMrDQWqicXKL8xdJg23oYVVqKNtm5AwvXQ";
const MANY_B: &str = "yRd4FhXfVGHXpsuZXPNkMrfD9GVj46pnjt";

/// The tests of the real-core training wallet carry its store and Platform work beside the full
/// run's load: its answers and the UI states after them can take longer than the frames' usual
/// patience. Allow the whole file more time rather than guess which answer the loaded machine
/// slows down (known flakes: the training token balances, the training Platform write's answer).
const READY_WAIT: Duration = Duration::from_secs(120);

/// [`wait_for`] with [`READY_WAIT`] for the real-core training wallet's files and answers.
fn wait_for_core(kit: &mut Kit, what: &str, done: impl Fn(&Kit) -> bool) {
    wait_for_within(kit, what, READY_WAIT, done);
}

fn visible_line(kit: &Kit, fragment: &str) -> String {
    kit.query_all_by(|n| n.label().is_some() || n.value().is_some())
        .flat_map(|n| {
            [n.value(), n.accesskit_node().label()]
                .into_iter()
                .flatten()
        })
        .find(|line| says(line, fragment))
        .unwrap_or_else(|| panic!("no visible node containing {fragment:?}"))
}

fn confirm_payment(kit: &mut Kit, password: &str) {
    let payments = kit.state().send.last_payment;
    if kit.state().send.source == 0 {
        wait_for_core(kit, "initial Core address validation", |kit| {
            let form = &kit.state().send;
            form.previewed == form.recipient.trim() && matches!(form.preview, Some(Ok(_)))
        });
    }
    let started = Instant::now();
    // The demo may still be opening its store and wallet when the form is up: that takes
    // longer than the frames' usual patience on a fresh process.
    while !ready(kit) {
        assert!(
            started.elapsed() < READY_WAIT,
            "no Check and send enabled: source {} to {:?} amount {:?} previewed {:?} \
             preview {:?} waiting {} result {:?} sync {:?}; shown {:?}",
            kit.state().send.source,
            kit.state().send.recipient,
            kit.state().send.amount,
            kit.state().send.previewed,
            kit.state().send.preview,
            kit.state().send.waiting,
            kit.state().send.result,
            kit.state()
                .snapshot
                .as_ref()
                .map(|snapshot| snapshot.sync.stage),
            painted_texts(kit)
        );
        kit.state()
            .core
            .wait_for_event(std::time::Duration::from_millis(5));
        kit.step();
    }
    press(kit, "Check and send");
    wait_for_core(
        kit,
        "the password field in the payment confirmation",
        |kit| kit.query_all_by_role(Role::PasswordInput).next().is_some(),
    );
    if kit.state().send.source == 0 {
        wait_for_core(kit, "the Core recipient preview", |kit| {
            kit.state().send.preview.is_some()
        });
        let form = &kit.state().send;
        assert!(
            form.preview.as_ref().is_some_and(Result::is_ok),
            "core preview failed: {:?}",
            form.preview
        );
        assert_eq!(form.previewed, form.recipient.trim());
        assert!(
            form.large.is_none() || form.large_ticked,
            "unexpected large payment"
        );
    }
    kit.query_all_by_role(Role::PasswordInput)
        .next()
        .unwrap()
        .focus();
    kit.run_steps(2);
    kit.query_all_by_role(Role::PasswordInput)
        .next()
        .unwrap()
        .type_text(password);
    kit.run_steps(2);
    wait_for_core(kit, "the ordinary confirmation", |kit| {
        enabled(kit, "Sign and send")
    });
    kit.run_steps(3);
    button(kit, "Sign and send").click_accesskit();
    kit.run_steps(2);
    assert_eq!(
        kit.state().send.last_payment,
        payments + 1,
        "the confirmation must dispatch one payment"
    );
}

/// The last look of a payment to two: each recipient's preview, one password, one payment.
fn confirm_many(kit: &mut Kit, password: &str) {
    let payments = kit.state().send.last_payment;
    let started = Instant::now();
    while !ready(kit) {
        assert!(
            started.elapsed() < READY_WAIT,
            "no Check and send enabled for two recipients: rows {:?} sync {:?}; shown {:?}",
            kit.state().send.many.as_ref().map(|many| many.rows.clone()),
            kit.state()
                .snapshot
                .as_ref()
                .map(|snapshot| snapshot.sync.stage),
            painted_texts(kit)
        );
        kit.state()
            .core
            .wait_for_event(std::time::Duration::from_millis(5));
        kit.step();
    }
    press(kit, "Check and send");
    wait_for_core(kit, "the recipients checked", |kit| {
        kit.state().send.many.as_ref().is_some_and(|many| {
            many.previews.len() == 2 && many.previews.values().all(Result::is_ok)
        })
    });
    wait_for_core(
        kit,
        "the password field in the payment confirmation",
        |kit| kit.query_all_by_role(Role::PasswordInput).next().is_some(),
    );
    kit.query_all_by_role(Role::PasswordInput)
        .next()
        .unwrap()
        .focus();
    kit.run_steps(2);
    kit.query_all_by_role(Role::PasswordInput)
        .next()
        .unwrap()
        .type_text(password);
    kit.run_steps(2);
    wait_for_core(kit, "the ordinary confirmation", |kit| {
        enabled(kit, "Sign and send to 2 recipients")
    });
    kit.run_steps(3);
    button(kit, "Sign and send to 2 recipients").click_accesskit();
    kit.run_steps(2);
    assert_eq!(
        kit.state().send.last_payment,
        payments + 1,
        "the confirmation must dispatch one payment"
    );
}

fn filled_form(dir: &std::path::Path, mode: &str, password: &str, creating: bool) -> Kit {
    let mode_args: &[&str] = if mode == "confirmed" {
        &["--demo"]
    } else if mode == "invalid" {
        &["--screen", "send-credits-invalid"]
    } else if mode == "unknown" {
        &["--screen", "send-credits-unknown"]
    } else if mode == "many" {
        &["--screen", "send-many"]
    } else {
        &["--screen", "send-many-unknown"]
    };
    let args: Vec<_> = mode_args
        .iter()
        .copied()
        .chain([
            "--network",
            "testnet",
            "--data-dir",
            dir.to_str().unwrap(),
            "--lang",
            "en",
        ])
        .map(str::to_owned)
        .collect();
    let launch = Launch::checked(&args).unwrap();
    let mut kit = Harness::builder()
        .with_size(egui::vec2(1440.0, 1000.0))
        .build_eframe(|cc| App::new(cc, launch).unwrap());
    let action = if creating {
        "Create a wallet"
    } else {
        "Open the wallet"
    };
    wait_for_core(&mut kit, "the wallet password form", |kit| {
        kit.query_all_by_role(Role::PasswordInput).count() == if creating { 2 } else { 1 }
    });
    if !creating {
        type_password(&mut kit, "incorrect");
        button(&kit, action).click();
        wait_for_core(&mut kit, "wrong vault password refused", |kit| {
            has_words(kit, "Wrong password")
        });
        let field = kit.query_all_by_role(Role::PasswordInput).next().unwrap();
        field.click();
        kit.run_steps(1);
    }
    for index in 0..if creating { 2 } else { 1 } {
        kit.query_all_by_role(Role::PasswordInput)
            .nth(index)
            .unwrap()
            .click();
        kit.run_steps(2);
        kit.query_all_by_role(Role::PasswordInput)
            .nth(index)
            .unwrap()
            .type_text(password);
        kit.run_steps(2);
    }
    button(&kit, action).click();
    if mode == "confirmed" {
        wait_for_core(&mut kit, "the training wallet overview", |kit| {
            kit.state().screen == crate::screens::Screen::Overview && has_text(kit, "Send")
        });
        kit.query_all_by_role_and_label(Role::Button, "Send")
            .min_by(|a, b| a.rect().left().total_cmp(&b.rect().left()))
            .expect("Send in the sidebar")
            .click();
        kit.run_steps(3);
    }
    wait_for_core(&mut kit, "the empty Send form", |kit| {
        has_text(kit, "Check and send") && kit.query_all_by_role(Role::TextInput).count() >= 2
    });
    if matches!(mode, "many" | "many-unknown") {
        wait_for_core(
            &mut kit,
            "the funded Core balance on the Send form",
            |kit| {
                kit.state()
                    .snapshot
                    .as_ref()
                    .and_then(|snapshot| snapshot.wallet.as_ref())
                    .is_some_and(|wallet| wallet.balances.core >= 10_000_000)
            },
        );
        // The preset opens the payment to two by itself (R5): the test does not put the
        // rows into the form behind the interface.
        let many = kit
            .state()
            .send
            .many
            .as_ref()
            .expect("the preset opens two recipients");
        assert_eq!(many.rows.len(), 2);
        assert_eq!(
            many.rows
                .iter()
                .map(|row| row.to.as_str())
                .collect::<Vec<_>>(),
            vec![MANY_A, MANY_B]
        );
        assert_eq!(
            many.rows
                .iter()
                .map(|row| row.amount.as_str())
                .collect::<Vec<_>>(),
            vec!["0.0100", "0.0200"]
        );
        assert!(
            kit.state().settings.is_on("advanced"),
            "the preset turns the advanced features on"
        );
        kit.run_steps(4);
        return kit;
    }
    wait_for_core(
        &mut kit,
        "the identity credit balance on the Send form",
        |kit| {
            kit.state()
                .snapshot
                .as_ref()
                .and_then(|s| s.wallet.as_ref())
                .is_some_and(|w| w.balances.credits_read && w.balances.credits > 0)
                && kit
                    .query_all_by_role_and_label(Role::RadioButton, "Credits")
                    .next()
                    .is_some()
        },
    );
    let credits = kit.get_by_role_and_label(Role::RadioButton, "Credits");
    credits.click();
    kit.run_steps(2);
    fill_payment(&mut kit, PAYEE);
    kit
}

fn fill_payment(kit: &mut Kit, recipient: &str) {
    for (index, value) in [recipient, "0.01"].into_iter().enumerate() {
        let mut fields: Vec<_> = kit.query_all_by_role(Role::TextInput).collect();
        fields.sort_by(|a, b| a.rect().top().total_cmp(&b.rect().top()));
        fields[index].click();
        drop(fields);
        kit.run_steps(2);
        kit.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        kit.run_steps(1);
        kit.query_by(|n| n.is_focused()).unwrap().type_text(value);
        kit.run_steps(2);
    }
    assert_eq!(kit.state().send.recipient, recipient);
    assert_eq!(kit.state().send.amount, "0.01");
}

fn submissions(dir: &std::path::Path) -> Vec<String> {
    std::fs::read_to_string(dir.join("submissions.log"))
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect()
}

/// The coins the core reports for one `ListCoins` ask.
fn list_coins(kit: &Kit, ask: u64) -> Vec<evolite_api::Coin> {
    use evolite_api::{Command, Event};
    let core = &kit.state().core;
    core.send(Command::ListCoins { ask });
    wait_for_core_event(core, |event| match event {
        Event::Coins {
            ask: answered,
            result,
        } if answered == ask => Some(result.expect("the wallet can list its coins")),
        _ => None,
    })
}

/// The History's credit transfers to the payee in the current snapshot.
fn payee_rows(kit: &Kit) -> Vec<evolite_api::Activity> {
    kit.state()
        .snapshot
        .as_ref()
        .and_then(|snapshot| snapshot.wallet.as_ref())
        .map(|wallet| {
            wallet
                .activity
                .iter()
                .filter(
                    |row| matches!(&row.kind, ActivityKind::CreditTransfer { to } if to == PAYEE),
                )
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

fn close_demo(kit: Kit, dir: &std::path::Path) {
    drop(kit);
    let lock = std::fs::OpenOptions::new()
        .write(true)
        .open(dir.join("evolite.lock"))
        .unwrap();
    let started = Instant::now();
    loop {
        match lock.try_lock() {
            Ok(()) => break,
            Err(std::fs::TryLockError::WouldBlock) if started.elapsed() < READY_WAIT => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => panic!("demo did not close: {e}"),
        }
    }
}

#[allow(
    clippy::too_many_lines,
    reason = "one walk through the credit demo: form, answer, history, retry and reopening"
)]
fn run_credit_demo(mode: &str) {
    let _turn = take_turn();
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "evolite-credit-demo-{}-{nonce}",
        std::process::id()
    ));
    std::fs::create_dir(&dir).unwrap();
    let profile = dir.join("interactive-demo");
    let scenario = profile.join(format!("training-{mode}"));
    let password = zeroize::Zeroizing::new(format!("Demo-{nonce}-a9!"));
    let mut kit = filled_form(&dir, mode, &password, true);
    confirm_payment(&mut kit, &password);
    let confirmed = mode == "confirmed";
    let status = if confirmed {
        "Credits sent"
    } else {
        "Could not find out whether the operation went through"
    };
    wait_for_core(&mut kit, "the submitted payment's result", |kit| {
        kit.state().send.result.is_some()
    });
    kit.run_steps(3);
    assert!(
        has_words(&kit, status),
        "expected {status:?}; core result {:?}; visible messages {:?}",
        kit.state().send.result,
        painted_texts(&kit)
    );
    let sent = submissions(&scenario);
    assert_eq!(sent.len(), 1);
    println!(
        "{mode}: {}; submissions={}",
        visible_line(&kit, status),
        sent.len()
    );
    if !confirmed {
        assert!(!has_words(&kit, "Credits sent"));
        assert_eq!(
            visible_line(&kit, status),
            crate::text::error_text(&evolite_api::CoreError::Unclear)
        );
        confirm_payment(&mut kit, &password);
        let refusal = "The earlier payment may still go through";
        let refused_line =
            crate::text::failed(tr!("Not sent"), &evolite_api::CoreError::PaymentOnItsWay);
        wait_for_core(&mut kit, refusal, |kit| has_words(kit, refusal));
        assert_eq!(visible_line(&kit, refusal), refused_line);
        let retried = submissions(&scenario);
        assert_eq!(retried, sent);
        println!(
            "{mode} retry: {}; submissions={}",
            visible_line(&kit, refusal),
            retried.len()
        );
    }
    let expected_balance = if confirmed { 3_999_990 } else { 5_000_000 };
    let balance_label = crate::format::balance(expected_balance);
    wait_for_core(
        &mut kit,
        "the current balance on the Credits source",
        |kit| has_words(kit, &balance_label) || painted_has(kit, &balance_label),
    );
    println!("{mode}: visible balance: {balance_label}");
    button(&kit, "History").click();
    let proof = if confirmed {
        Proof::Proved
    } else {
        Proof::Sending
    };
    let chip = crate::text::proof(proof).1;
    wait_for_core(&mut kit, "transfer and status in History", |kit| {
        has_words(kit, "Credit transfer to") && (has_words(kit, chip) || painted_has(kit, chip))
    });
    // The retry starts its own "being sent" line before the reservation refuses it: the
    // snapshot shows it until the core answers, so wait for the History to settle.
    wait_for_core(&mut kit, "one transfer in History", |kit| {
        payee_rows(kit).len() == 1
    });
    let wallet = kit
        .state()
        .snapshot
        .as_ref()
        .unwrap()
        .wallet
        .as_ref()
        .unwrap();
    let rows: Vec<_> = wallet
        .activity
        .iter()
        .filter(|row| matches!(&row.kind, ActivityKind::CreditTransfer { to } if to == PAYEE))
        .collect();
    assert_eq!(
        rows.len(),
        1,
        "credit transfer rows: {:?}",
        rows.iter()
            .map(|r| (r.id, r.proof, r.at, r.amount, &r.txid))
            .collect::<Vec<_>>()
    );
    assert_eq!(rows[0].proof, proof);
    let balance = wallet.balances.credits;
    assert_eq!(balance, expected_balance);
    assert_eq!(wallet.balances.core, 10_000_000);
    let address = wallet.core_address.clone();
    assert!(!address.is_empty(), "the wallet derives a receive address");
    if !confirmed {
        kit.state_mut().settings.set("workshop", true);
        kit.state().core.send(evolite_api::Command::SaveAddress {
            address: address.clone(),
            label: "Training payee".into(),
        });
        wait_for_core(&mut kit, "the saved address", |kit| {
            saved_address(kit, &address)
        });
    }
    println!(
        "{mode}: History: {}; status {chip}; one transfer; snapshot balance {balance} duffs",
        visible_line(&kit, "Credit transfer to")
    );
    if mode == "invalid" {
        assert!(!has_words(&kit, "cryptographically checked"));
        assert!(!has_words(&kit, "Credits sent"));
        close_demo(kit, &scenario);
        std::fs::remove_dir_all(dir).unwrap();
        return;
    }
    if confirmed {
        check_training_signature(&kit.state().core, &address, &password);
        check_training_names(&kit.state().core);
        kit.state().core.send(evolite_api::Command::Lock);
        wait_for_core(&mut kit, "the locked training wallet", |kit| {
            kit.state().snapshot.as_ref().is_some_and(|snapshot| {
                snapshot.vault == evolite_api::VaultState::Locked && snapshot.wallet.is_none()
            }) && kit.query_all_by_role(Role::PasswordInput).next().is_some()
        });
        type_password(&mut kit, &password);
        button(&kit, "Open the wallet").click();
        wait_for_core(&mut kit, "the same wallet after unlocking", |kit| {
            kit.state()
                .snapshot
                .as_ref()
                .and_then(|snapshot| snapshot.wallet.as_ref())
                .is_some_and(|wallet| {
                    wallet.balances.credits == expected_balance
                        && wallet.balances.core == 10_000_000
                })
        });
        check_core_funds(&mut kit, &address, &password, true);
    }
    close_demo(kit, &scenario);
    if !confirmed {
        let mut reopened = filled_form(&dir, mode, &password, false);
        assert!(reopened.state().settings.is_on("workshop"));
        assert!(crate::prefs::path(&scenario).is_file());
        assert!(!crate::prefs::path(&dir).exists());
        assert!(saved_address(&reopened, &address));
        let wallet = reopened
            .state()
            .snapshot
            .as_ref()
            .unwrap()
            .wallet
            .as_ref()
            .unwrap();
        assert_eq!(
            wallet.balances.core, 10_000_000,
            "one funding payment after reopening"
        );
        reopened
            .state()
            .core
            .send(evolite_api::Command::ForgetAddress {
                address: address.clone(),
            });
        wait_for_core(&mut reopened, "the address to be removed", |kit| {
            !saved_address(kit, &address)
        });
        confirm_payment(&mut reopened, &password);
        // The reservation found on disk refuses the repeat in its own words — the earlier
        // payment may still go through — not as a second unknown outcome.
        let refused_line =
            crate::text::failed(tr!("Not sent"), &evolite_api::CoreError::PaymentOnItsWay);
        wait_for_core(
            &mut reopened,
            "the earlier payment still pending after reopening",
            |kit| has_words(kit, &refused_line),
        );
        assert!(!has_words(&reopened, "Credits sent"));
        assert_eq!(
            visible_line(&reopened, "The earlier payment may still go through"),
            refused_line
        );
        let retried = submissions(&scenario);
        assert_eq!(retried, sent);
        println!(
            "reopened {mode} retry: {}; submissions={}",
            visible_line(&reopened, "The earlier payment may still go through"),
            retried.len()
        );
        check_core_funds(&mut reopened, &address, &password, false);
        close_demo(reopened, &scenario);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

fn run_many_demo(mode: &str, relayed: bool) {
    let _turn = take_turn();
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir =
        std::env::temp_dir().join(format!("evolite-many-demo-{}-{nonce}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    // The demo names its store after the simulated answer: delivered or lost.
    let scenario = dir.join("interactive-demo").join(if relayed {
        "training-confirmed"
    } else {
        "training-unknown"
    });
    let password = zeroize::Zeroizing::new(format!("Demo-{nonce}-a9!"));
    let mut kit = filled_form(&dir, mode, &password, true);
    let funding = list_coins(&kit, 30);
    assert_eq!(funding.len(), 1, "one funding coin");
    assert_eq!(funding[0].value, 10_000_000);
    confirm_many(&mut kit, &password);
    let started = Instant::now();
    // The training peers do not echo a lost transaction: the SPV client's own deadline is
    // a minute, longer than the frames' usual patience.
    while kit.state().send.result.is_none() {
        assert!(
            started.elapsed() < Duration::from_secs(90),
            "no payment result for two recipients: {:?}",
            kit.state().send.many.as_ref().map(|many| many.rows.clone())
        );
        kit.state()
            .core
            .wait_for_event(std::time::Duration::from_millis(5));
        kit.step();
    }
    let paid = match kit.state().send.result.clone().unwrap() {
        Ok(paid) => paid,
        Err(error) => panic!("the payment to two was refused: {error:?}"),
    };
    assert_eq!(paid.relayed, relayed);
    assert_eq!(paid.amount, 3_000_000);
    assert!(paid.fee > 0);
    assert_eq!(paid.txid.len(), 64);
    assert!(
        kit.state().send.many.is_none(),
        "the rows went with the payment"
    );
    let expected_balance = 10_000_000 - 3_000_000 - paid.fee;
    wait_for_core(&mut kit, "the current Core balance", |kit| {
        kit.state()
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.wallet.as_ref())
            .is_some_and(|wallet| wallet.balances.core == expected_balance)
    });
    button(&kit, "History").click();
    wait_for_core(&mut kit, "the payment to two in History", |kit| {
        kit.state()
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.wallet.as_ref())
            .is_some_and(|wallet| {
                wallet
                    .activity
                    .iter()
                    .any(|row| row.txid.as_deref() == Some(&paid.txid))
            })
    });
    let row = kit
        .state()
        .snapshot
        .as_ref()
        .unwrap()
        .wallet
        .as_ref()
        .unwrap()
        .activity
        .iter()
        .find(|row| row.txid.as_deref() == Some(&paid.txid))
        .cloned()
        .unwrap();
    assert_eq!(row.amount, -3_000_000 - paid.fee);
    assert_eq!(crate::text::activity_title(&row), "Sent to 2 recipients");
    let recipients = crate::text::sent_to(&row);
    assert_eq!(recipients.len(), 2);
    assert_eq!(
        recipients
            .iter()
            .map(|row| row.amount)
            .sum::<evolite_api::Duffs>(),
        3_000_000
    );
    assert!(matches!(row.proof, Proof::Sending | Proof::Mempool));
    println!(
        "{mode}: History: {}; relayed={}; fee={}; balance {expected_balance}",
        crate::text::activity_title(&row),
        paid.relayed,
        paid.fee
    );
    // The paid input stays reserved: the form must not offer it a second time.
    let core = &kit.state().core;
    core.send(evolite_api::Command::Spend {
        op: evolite_api::Spend::SendMany {
            id: 31,
            recipients: vec![evolite_api::SendTo {
                to: MANY_A.into(),
                amount: 1_000_000,
                all: false,
            }],
            note: None,
            rate: None,
            coins: Some(evolite_api::CoinChoice::Within {
                coins: vec![funding[0].outpoint.clone()],
                all: false,
                allowed: Default::default(),
            }),
            fee_rate: None,
            fee_shown: None,
        },
        password: Some(evolite_api::Password::new(password.to_string())),
        ask: 31,
        large_confirmed: false,
    });
    let retry = wait_for_core_event(core, |event| match event {
        evolite_api::Event::Sent { id: 31, result } => Some(result),
        _ => None,
    });
    assert!(retry.is_err(), "the paid input was submitted a second time");
    assert!(
        !list_coins(&kit, 32)
            .iter()
            .any(|coin| coin.outpoint == funding[0].outpoint
                && coin.state == evolite_api::CoinState::Final),
        "the paid input cannot be selected again"
    );
    close_demo(kit, &scenario);
    std::fs::remove_dir_all(dir).unwrap();
}

fn check_training_signature(core: &TestCore, address: &str, password: &str) {
    use evolite_api::{Command, CoreError, Event, Password};
    let sign = || {
        core.send(Command::SignMessage {
            address: address.to_owned(),
            message: "Offline training wallet".into(),
            password: Password::new(password.to_owned()),
        });
        wait_for_core_event(core, |event| match event {
            Event::MessageSigned(answer) => Some(answer),
            _ => None,
        })
    };
    assert!(matches!(sign(), Err(CoreError::NotAvailable(_))));
    core.send(Command::AdvancedFeatures { on: true });
    let signed = sign().expect("the unlocked wallet signs its own address");
    assert!(!signed.is_empty());
    core.send(Command::AdvancedFeatures { on: false });
}

fn check_training_names(core: &TestCore) {
    use evolite_api::{Command, Event, NameCheck};
    for (label, expected) in [
        ("training-wallet-2026", NameCheck::Available),
        ("demo", NameCheck::NeedsVote),
    ] {
        core.send(Command::CheckName {
            label: label.into(),
        });
        let result = wait_for_core_event(core, |event| match event {
            Event::NameChecked {
                label: asked,
                result,
            } if asked == label => Some(result),
            _ => None,
        });
        assert_eq!(result, Ok(expected));
    }
}

fn check_core_funds(kit: &mut Kit, recipient: &str, password: &str, relay: bool) {
    use evolite_api::{CoinState, Command, CoreError, Event, Source, Spend};
    let coins = list_coins(kit, 18);
    assert_eq!(coins.len(), 1);
    assert_eq!(coins[0].value, 10_000_000);
    assert_eq!(coins[0].state, CoinState::Final);
    let mut submitted = None;
    for (id, amount) in [(19, 20_000_000), (20, 1_000_000)] {
        let result = if amount <= coins[0].value {
            kit.query_all_by_role_and_label(Role::Button, "Send")
                .min_by(|a, b| a.rect().left().total_cmp(&b.rect().left()))
                .expect("Send in the sidebar")
                .click();
            kit.run_steps(3);
            kit.get_by_role_and_label(Role::RadioButton, "Core").click();
            kit.run_steps(2);
            fill_payment(kit, recipient);
            confirm_payment(kit, password);
            let start = Instant::now();
            while kit.state().send.result.is_none() {
                assert!(
                    start.elapsed() < Duration::from_secs(90),
                    "no Core payment result"
                );
                std::thread::sleep(Duration::from_millis(10));
                kit.step();
            }
            kit.state().send.result.clone().unwrap()
        } else {
            let core = &kit.state().core;
            core.send(Command::Spend {
                op: Spend::Send {
                    id,
                    from: Source::Core,
                    to: recipient.into(),
                    amount,
                    note: None,
                    rate: None,
                    coins: None,
                    fee_rate: None,
                    fee_shown: None,
                },
                password: Some(evolite_api::Password::new(password.to_owned())),
                ask: id,
                large_confirmed: false,
            });
            // The SPV client's normal deadline for a peer that did not echo the txid is one minute.
            core_event_before(core, Duration::from_secs(90), |event| match event {
                Event::Sent {
                    id: payment,
                    result,
                } if payment == id => Some(result),
                _ => None,
            })
        };
        if amount > coins[0].value {
            assert_eq!(result.unwrap_err(), CoreError::NotEnough);
            assert_eq!(list_coins(kit, 21), coins);
        } else {
            let paid = result.expect("the signed transaction reached the training peer");
            assert_eq!(paid.relayed, relay);
            assert_eq!(paid.amount, amount);
            assert!(paid.fee > 0);
            assert_eq!(paid.txid.len(), 64);
            println!(
                "offline Core payment: relayed={}; fee={}",
                paid.relayed, paid.fee
            );
            submitted = Some(paid);
        }
    }
    let paid = submitted.expect("the ordinary form submitted a transaction");
    let available_again = |after: &[evolite_api::Coin]| {
        after
            .iter()
            .any(|coin| coin.outpoint == coins[0].outpoint && coin.state == CoinState::Final)
    };
    assert!(
        !available_again(&list_coins(kit, 22)),
        "the paid input cannot be selected again"
    );
    let core = &kit.state().core;
    core.send(Command::Lock);
    wait_for_core_event(core, |event| match event {
        Event::Snapshot(snapshot) if snapshot.vault == evolite_api::VaultState::Locked => Some(()),
        _ => None,
    });
    core.send(Command::Unlock {
        password: evolite_api::Password::new(password.to_owned()),
    });
    let wallet = wait_for_core_event(core, |event| match event {
        Event::Snapshot(snapshot) => snapshot.wallet.filter(|w| {
            w.activity
                .iter()
                .any(|a| a.txid.as_deref() == Some(&paid.txid))
        }),
        _ => None,
    });
    let row = wallet
        .activity
        .iter()
        .find(|a| a.txid.as_deref() == Some(&paid.txid))
        .unwrap();
    assert!(matches!(row.proof, Proof::Sending | Proof::Mempool));
    println!(
        "reopened Core history: {:?}; fee {:?}; balance {}",
        row.proof, row.fee, wallet.balances.core
    );
    assert_eq!(wallet.balances.core, 10_000_000 - paid.fee);
    assert_eq!(
        wallet
            .activity
            .iter()
            .filter(|a| a.txid.as_deref() == Some(&paid.txid))
            .count(),
        1
    );
    core.send(Command::Spend {
        op: Spend::Send {
            id: 24,
            from: Source::Core,
            to: recipient.into(),
            amount: paid.amount,
            note: None,
            rate: None,
            coins: Some(evolite_api::CoinChoice::Within {
                coins: vec![coins[0].outpoint.clone()],
                all: false,
                allowed: Default::default(),
            }),
            fee_rate: None,
            fee_shown: None,
        },
        password: Some(evolite_api::Password::new(password.to_owned())),
        ask: 24,
        large_confirmed: false,
    });
    let retry = wait_for_core_event(core, |event| match event {
        Event::Sent { id: 24, result } => Some(result),
        _ => None,
    });
    assert!(
        retry.is_err(),
        "the reserved input was submitted a second time"
    );
    assert!(
        !available_again(&list_coins(kit, 23)),
        "unlocking must not restore the already paid fixture input"
    );
}

fn wait_for_core_event<T>(
    core: &TestCore,
    select: impl FnMut(evolite_api::Event) -> Option<T>,
) -> T {
    core_event_before(core, READY_WAIT, select)
}

fn core_event_before<T>(
    core: &TestCore,
    patience: Duration,
    mut select: impl FnMut(evolite_api::Event) -> Option<T>,
) -> T {
    let started = Instant::now();
    loop {
        if let Some(result) = core.events().into_iter().find_map(&mut select) {
            return result;
        }
        assert!(started.elapsed() < patience, "wallet did not answer");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn saved_address(kit: &Kit, address: &str) -> bool {
    kit.state()
        .snapshot
        .as_ref()
        .and_then(|snapshot| snapshot.wallet.as_ref())
        .is_some_and(|wallet| {
            wallet
                .address_book
                .iter()
                .any(|entry| entry.address == address && entry.label == "Training payee")
        })
}

fn open_training_wallet(kit: &Kit) -> &evolite_api::Wallet {
    kit.state()
        .snapshot
        .as_ref()
        .and_then(|snapshot| snapshot.wallet.as_ref())
        .expect("the open training wallet")
}

/// Stage 3.1's reads: the identity, its keys, names, profile and contacts come from the
/// training store; no Platform read goes to the network.
fn check_training_identity_reads(kit: &mut Kit) {
    use crate::screens::Screen;
    use evolite_api::ContactState;

    kit.state_mut().screen = Screen::Identity;
    wait_for_core(kit, "the training identity's name and profile", |kit| {
        has_words(kit, "@trainer") && has_words(kit, "Training wallet")
    });
    let identity = open_training_wallet(kit)
        .identity
        .as_ref()
        .expect("the shown identity");
    let listed: Vec<_> = identity.names.iter().filter(|n| n.listed()).collect();
    assert_eq!(listed.len(), 1, "the name is seeded once: {listed:?}");
    assert_eq!(listed[0].label, "trainer");
    assert_eq!(
        identity.profile.as_ref().and_then(|p| p.display.as_deref()),
        Some("Training wallet")
    );
    assert_eq!(identity.keys.len(), 6, "the six keys of a new identity");

    // K1 is Advanced only: Simple sends the keys screen back to the identity.
    kit.state_mut().settings.set("advanced", true);
    kit.state_mut().screen = Screen::IdentityKeys;
    kit.run_steps(2);
    wait_for_core(kit, "the keys read to finish", |kit| {
        has_words(kit, "All keys") && has_words(kit, "checked ") && !has_words(kit, "not checked")
    });
    assert!(
        !has_words(kit, "not read again: the keys as last seen"),
        "the keys are the training store's, with no network read to fail"
    );
    assert_eq!(
        open_training_wallet(kit)
            .identity
            .as_ref()
            .expect("the shown identity")
            .keys
            .len(),
        6
    );

    kit.state_mut().screen = Screen::Contacts;
    wait_for_core(kit, "the training contacts by name", |kit| {
        has_words(kit, "Training friend") && has_words(kit, "Training stranger")
    });
    let w = open_training_wallet(kit);
    assert_eq!(w.contacts.len(), 2, "one contact and one request");
    assert!(
        w.contacts.iter().any(|c| {
            c.name.as_deref() == Some("friend") && c.state == ContactState::Established
        })
    );
    assert!(
        w.contacts.iter().any(|c| {
            c.name.as_deref() == Some("stranger") && c.state == ContactState::Incoming
        })
    );
}

#[test]
fn training_identity_reads_name_profile_keys_and_contacts() {
    let _turn = take_turn();
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "evolite-identity-demo-{}-{nonce}",
        std::process::id()
    ));
    std::fs::create_dir(&dir).unwrap();
    let profile = dir.join("interactive-demo");
    let scenario = profile.join("training-confirmed");
    let password = zeroize::Zeroizing::new(format!("Demo-{nonce}-a9!"));

    let mut kit = filled_form(&dir, "confirmed", &password, true);
    check_training_identity_reads(&mut kit);
    close_demo(kit, &scenario);

    // The store keeps the directory: reopening seeds nothing twice.
    let mut reopened = filled_form(&dir, "confirmed", &password, false);
    check_training_identity_reads(&mut reopened);
    close_demo(reopened, &scenario);
    std::fs::remove_dir_all(dir).unwrap();
}

/// The training network's contracts the token test adds from: the garden's points, a token the
/// identity does not hold, by its contract id.
const TRAINING_GARDEN: &str = "2RJD1KnDRGEkvuFfAGrJ7PD28LRE9LRDjZznDywagzmr";

/// The training identity's tokens as the snapshot has them.
fn training_token_rows(kit: &Kit) -> Vec<evolite_api::tokens::TokenRow> {
    kit.state()
        .snapshot
        .as_ref()
        .and_then(|snapshot| snapshot.wallet.as_ref())
        .map(|wallet| wallet.tokens.rows.clone())
        .unwrap_or_default()
}

fn training_token<'a>(
    rows: &'a [evolite_api::tokens::TokenRow],
    name: &str,
) -> &'a evolite_api::tokens::TokenRow {
    rows.iter()
        .find(|row| evolite_api::tokens::name_in(&row.info, "en") == name)
        .unwrap_or_else(|| panic!("the training token «{name}» in {rows:?}"))
}

/// Stage 4.1's reads: «Find my tokens» finds what the training identity holds, with the
/// balances and states the training network has, and adds the tokens found by id or by a word.
fn check_training_token_reads(kit: &mut Kit) {
    use crate::screens::Screen;
    use evolite_api::tokens::TokenOrigin;

    kit.state_mut().screen = Screen::Tokens;
    wait_for_core(kit, "the training tokens' rows", |kit| {
        has_text(kit, "Evo Coffee") && has_text(kit, "Workshop Hours")
    });
    wait_for_core(kit, "the training balances", |kit| {
        let rows = training_token_rows(kit);
        !rows.is_empty() && rows.iter().all(|row| row.balance.is_some())
    });
    kit.run_steps(2);

    let rows = training_token_rows(kit);
    assert_eq!(rows.len(), 5, "the tokens the identity holds: {rows:?}");
    let coffee = training_token(&rows, "Evo Coffee");
    assert_eq!(coffee.balance, Some(12_550), "two decimals");
    assert_eq!(coffee.origin, TokenOrigin::Found);
    assert_eq!(coffee.paused, Some(false));
    assert_eq!(coffee.frozen, Some(false));
    let gold = training_token(&rows, "Testnet Gold");
    assert_eq!(gold.balance, Some(1_000_000_000), "eight decimals");
    assert_eq!(gold.paused, Some(true), "the issuer paused it");
    let ticket = training_token(&rows, "Meetup Ticket");
    assert_eq!(ticket.balance, Some(3));
    assert_eq!(ticket.frozen, Some(true), "the balance is frozen");
    let badge = training_token(&rows, "Speaker Badge");
    assert_eq!(badge.balance, Some(1));
    assert!(
        !badge.info.transferable,
        "the issuer made it non-transferable"
    );
    assert!(
        !rows
            .iter()
            .any(|row| evolite_api::tokens::name_in(&row.info, "en") == "Garden Points"),
        "a found token at zero is not followed"
    );

    // The screen says each state as the archive's words do.
    assert!(has_text(kit, "125.50"), "Evo Coffee's balance");
    assert!(has_words(kit, "found automatically"));
    assert!(has_text(
        kit,
        "The issuer paused the token — transfers are not available now."
    ));
    assert!(has_text(
        kit,
        "The issuer froze this balance — it cannot be sent."
    ));
    assert!(has_text(
        kit,
        "This token cannot be transferred: its issuer decided so."
    ));
}

/// Asks the add dialog `query` and adds what it found, as the person does.
fn add_training_token(kit: &mut Kit, query: &str, name: &str) {
    use crate::screens::tokens::AddState;

    let (add, command) = AddState::asking(query).expect("a query");
    kit.state_mut().tokens.adding = Some(add);
    kit.state_mut().core.send(command);
    wait_for_core(kit, "the found token", |kit| {
        kit.state()
            .tokens
            .adding
            .as_ref()
            .is_some_and(AddState::answered)
    });
    kit.run_steps(2);
    assert!(has_text(kit, name), "the found row «{name}»");
    let add = button(kit, "Add");
    assert!(!add.accesskit_node().is_disabled(), "«Add» takes the click");
    add.click();
    wait_for_core(kit, "the added token's row", |kit| {
        training_token_rows(kit)
            .iter()
            .any(|row| evolite_api::tokens::name_in(&row.info, "en") == name)
    });
    button(kit, "Cancel").click();
    kit.run_steps(2);
}

/// What the token reads left in the store: both tokens added by hand, at zero, beside the five
/// the pass found.
fn check_training_tokens_kept(kit: &mut Kit) {
    use crate::screens::Screen;
    use evolite_api::tokens::TokenOrigin;

    kit.state_mut().screen = Screen::Tokens;
    wait_for_core(kit, "the kept token rows", |kit| {
        let rows = training_token_rows(kit);
        rows.len() == 7 && rows.iter().all(|row| row.balance.is_some())
    });
    kit.run_steps(2);
    let rows = training_token_rows(kit);
    for name in ["Garden Points", "Evo Shares"] {
        let row = training_token(&rows, name);
        assert_eq!(row.origin, TokenOrigin::ByHand, "{name} was added by hand");
        assert_eq!(row.balance, Some(0), "{name} has nothing");
    }
    assert!(has_text(
        kit,
        "The balance is 0 — there is nothing to send."
    ));
}

#[test]
fn training_tokens_are_found_by_the_pass_and_added_by_hand() {
    let _turn = take_turn();
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "evolite-tokens-demo-{}-{nonce}",
        std::process::id()
    ));
    std::fs::create_dir(&dir).unwrap();
    let profile = dir.join("interactive-demo");
    let scenario = profile.join("training-confirmed");
    let password = zeroize::Zeroizing::new(format!("Demo-{nonce}-a9!"));

    let mut kit = filled_form(&dir, "confirmed", &password, true);
    check_training_token_reads(&mut kit);
    add_training_token(&mut kit, TRAINING_GARDEN, "Garden Points");
    add_training_token(&mut kit, "shares", "Evo Shares");
    wait_for_core(&mut kit, "the added tokens' zero balances", |kit| {
        let rows = training_token_rows(kit);
        ["Garden Points", "Evo Shares"].iter().all(|name| {
            rows.iter().any(|row| {
                evolite_api::tokens::name_in(&row.info, "en") == *name && row.balance == Some(0)
            })
        })
    });
    close_demo(kit, &scenario);

    // The store keeps tokens.json: adding twice is not needed, and the pass does not undo it.
    let mut reopened = filled_form(&dir, "confirmed", &password, false);
    check_training_tokens_kept(&mut reopened);
    close_demo(reopened, &scenario);
    std::fs::remove_dir_all(dir).unwrap();
}

/// Sends one training Platform write as a screen would and waits until the app has taken the
/// core's answer: what the test's snapshot notes of it, `(what, ok)`.
fn training_write(
    kit: &mut Kit,
    password: &str,
    what: &str,
    ask: u64,
    op: evolite_api::Spend,
) -> (String, bool) {
    kit.state_mut().last_done = None;
    kit.state().core.send(evolite_api::Command::Spend {
        op,
        password: Some(evolite_api::Password::new(password.to_owned())),
        ask,
        large_confirmed: true,
    });
    wait_for_core(kit, "the training Platform write's answer", |kit| {
        kit.state()
            .last_done
            .as_ref()
            .is_some_and(|(done, _)| done.starts_with(what))
    });
    kit.state().last_done.clone().expect("the write answer")
}

fn identity_names(kit: &Kit) -> Vec<String> {
    open_training_wallet(kit)
        .identity
        .as_ref()
        .expect("the shown identity")
        .names
        .iter()
        .filter(|n| n.listed())
        .map(|n| n.label.clone())
        .collect()
}

fn identity_choices(kit: &Kit) -> Vec<evolite_api::IdentityChoice> {
    open_training_wallet(kit).identities.clone()
}

fn choice_named(kit: &Kit, name: &str) -> Option<evolite_api::IdentityChoice> {
    identity_choices(kit)
        .into_iter()
        .find(|choice| choice.name.as_deref() == Some(name))
}

/// The training Platform's pending locks, as the demo's `pending.json` keeps them.
fn training_pending(scenario: &std::path::Path) -> serde_json::Value {
    std::fs::read_to_string(scenario.join("pending.json"))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_else(|| serde_json::json!({ "creations": [], "top_ups": [] }))
}

fn save_training_pending(scenario: &std::path::Path, pending: &serde_json::Value) {
    std::fs::write(
        scenario.join("pending.json"),
        serde_json::to_string(pending).unwrap(),
    )
    .unwrap();
}

/// Stage 3.2: the paid writes go through the in-process Platform — the name, the profile and
/// the contact requests are charged, kept, and read back after a restart.
#[test]
fn training_identity_writes_are_paid_and_kept() {
    use evolite_api::{ContactState, Spend};

    let _turn = take_turn();
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "evolite-identity-writes-{}-{nonce}",
        std::process::id()
    ));
    std::fs::create_dir(&dir).unwrap();
    let profile = dir.join("interactive-demo");
    let scenario = profile.join("training-confirmed");
    let password = zeroize::Zeroizing::new(format!("Demo-{nonce}-a9!"));

    let mut kit = filled_form(&dir, "confirmed", &password, true);
    check_training_identity_reads(&mut kit);
    assert_eq!(
        open_training_wallet(&kit).balances.credits,
        5_000_000,
        "the training identity's credits"
    );

    // A second name: charged at the regular price, then read back as ours and taken.
    let (done, ok) = training_write(
        &mut kit,
        &password,
        "Name",
        30,
        Spend::AddName {
            name: "training-second-2".into(),
            contest_fund: None,
            link: None,
        },
    );
    assert!(ok, "the name write failed: {done}");
    wait_for_core(&mut kit, "the second name of the identity", |kit| {
        identity_names(kit).iter().any(|n| n == "training-second-2")
    });
    assert_eq!(open_training_wallet(&kit).balances.credits, 4_935_000);
    check_training_names_taken(&kit, "training-second-2");

    // The profile: the display name and the message are what the identity now shows.
    let (done, ok) = training_write(
        &mut kit,
        &password,
        "Profile",
        31,
        Spend::SaveProfile {
            display: "Training two".into(),
            about: "Written offline".into(),
            avatar_url: None,
        },
    );
    assert!(ok, "the profile write failed: {done}");
    wait_for_core(&mut kit, "the written profile", |kit| {
        open_training_wallet(kit)
            .identity
            .as_ref()
            .and_then(|i| i.profile.as_ref())
            .is_some_and(|p| {
                p.display.as_deref() == Some("Training two")
                    && p.about.as_deref() == Some("Written offline")
            })
    });
    assert_eq!(open_training_wallet(&kit).balances.credits, 4_873_000);

    // A request to someone who is nobody's contact yet.
    let owner = open_training_wallet(&kit)
        .identity
        .as_ref()
        .unwrap()
        .id
        .clone();
    // Base58 of the training transport's newcomer ([0x53; 32]).
    let newcomer = "6cGXszer5keoaWm8Co5G9f4KGBThuGz4NsKTqYij1emg";
    let (done, ok) = training_write(
        &mut kit,
        &password,
        "Contact",
        32,
        Spend::AddContact {
            name: "newcomer".into(),
            terms: evolite_api::ContactTerms::new(
                &owner,
                newcomer,
                evolite_api::ContactsChannel::Public,
                None,
            ),
        },
    );
    assert!(ok, "the contact write failed: {done}");
    wait_for_core(&mut kit, "the request to the newcomer", |kit| {
        open_training_wallet(kit)
            .contacts
            .iter()
            .any(|c| c.name.as_deref() == Some("newcomer") && c.state == ContactState::Outgoing)
    });
    assert_eq!(open_training_wallet(&kit).balances.credits, 4_768_000);

    // Answering the waiting request makes the contact.
    let stranger = open_training_wallet(&kit)
        .contacts
        .iter()
        .find(|c| c.name.as_deref() == Some("stranger"))
        .expect("the training stranger's request")
        .identity_id
        .clone();
    let (done, ok) = training_write(
        &mut kit,
        &password,
        "Contact",
        33,
        Spend::AcceptContact {
            terms: evolite_api::ContactTerms::new(
                &owner,
                &stranger,
                evolite_api::ContactsChannel::Public,
                Some(false),
            ),
        },
    );
    assert!(ok, "accepting the request failed: {done}");
    wait_for_core(&mut kit, "the accepted contact", |kit| {
        open_training_wallet(kit)
            .contacts
            .iter()
            .any(|c| c.name.as_deref() == Some("stranger") && c.state == ContactState::Established)
    });
    assert_eq!(open_training_wallet(&kit).balances.credits, 4_663_000);
    close_demo(kit, &scenario);

    // The store keeps it all: reopening neither seeds twice nor loses a write.
    let mut reopened = filled_form(&dir, "confirmed", &password, false);
    wait_for_core(&mut reopened, "the kept writes", |kit| {
        identity_names(kit).len() == 2 && open_training_wallet(kit).contacts.len() == 3
    });
    let w = open_training_wallet(&reopened);
    assert_eq!(w.balances.credits, 4_663_000, "the charged fees are kept");
    let identity = w.identity.as_ref().expect("the shown identity");
    assert!(
        identity
            .names
            .iter()
            .any(|n| n.label == "training-second-2")
    );
    assert_eq!(
        identity.profile.as_ref().and_then(|p| p.display.as_deref()),
        Some("Training two")
    );
    assert!(
        w.contacts.iter().any(|c| {
            c.name.as_deref() == Some("newcomer") && c.state == ContactState::Outgoing
        })
    );
    assert!(w.contacts.iter().any(|c| {
        c.name.as_deref() == Some("stranger") && c.state == ContactState::Established
    }));
    close_demo(reopened, &scenario);
    std::fs::remove_dir_all(dir).unwrap();
}

/// A write whose answer the training peer loses changes nothing and is not paid again: a
/// repeat waits for the one that may still land.
#[test]
fn unknown_training_identity_write_is_not_repeated() {
    use evolite_api::{Command, NameCheck, Spend};

    let _turn = take_turn();
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "evolite-identity-lost-{}-{nonce}",
        std::process::id()
    ));
    std::fs::create_dir(&dir).unwrap();
    let profile = dir.join("interactive-demo");
    let scenario = profile.join("training-unknown");
    let password = zeroize::Zeroizing::new(format!("Demo-{nonce}-a9!"));

    let mut kit = filled_form(&dir, "unknown", &password, true);
    assert_eq!(identity_names(&kit), vec!["trainer".to_owned()]);
    assert_eq!(open_training_wallet(&kit).balances.credits, 5_000_000);

    let (done, ok) = training_write(
        &mut kit,
        &password,
        "Name",
        40,
        Spend::AddName {
            name: "training-lost-2".into(),
            contest_fund: None,
            link: None,
        },
    );
    assert!(!ok, "the lost write must not look done: {done}");
    assert!(done.contains("Unclear"), "the lost write's answer: {done}");
    wait_for_core(&mut kit, "the store after the lost write", |kit| {
        identity_names(kit) == vec!["trainer".to_owned()]
            && open_training_wallet(kit).balances.credits == 5_000_000
    });
    kit.state().core.send(Command::CheckName {
        label: "training-lost-2".into(),
    });
    let taken = wait_for_core_event(&kit.state().core, |event| match event {
        evolite_api::Event::NameChecked { label, result } if label == "training-lost-2" => {
            Some(result)
        }
        _ => None,
    });
    assert_eq!(taken, Ok(NameCheck::Available), "the write left no name");

    let (done, ok) = training_write(
        &mut kit,
        &password,
        "Name",
        41,
        Spend::AddName {
            name: "training-lost-2".into(),
            contest_fund: None,
            link: None,
        },
    );
    assert!(!ok, "a repeat must be refused: {done}");
    assert!(
        done.contains("may still go through"),
        "the repeat waits for the write that may land: {done}"
    );
    assert_eq!(open_training_wallet(&kit).balances.credits, 5_000_000);
    assert_eq!(identity_names(&kit), vec!["trainer".to_owned()]);
    close_demo(kit, &scenario);
    std::fs::remove_dir_all(dir).unwrap();
}

/// Stage 3.3: an identity is created from Core funds, its name registered by the training
/// Platform, and the new identity is chosen; the choice and the credits survive a restart.
#[test]
fn training_identity_is_created_named_and_chosen() {
    use evolite_api::{Command, Spend};

    const NEW: &str = "training-trainee-2";
    let _turn = take_turn();
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "evolite-identity-create-{}-{nonce}",
        std::process::id()
    ));
    std::fs::create_dir(&dir).unwrap();
    let profile = dir.join("interactive-demo");
    let scenario = profile.join("training-confirmed");
    let password = zeroize::Zeroizing::new(format!("Demo-{nonce}-a9!"));

    let mut kit = filled_form(&dir, "confirmed", &password, true);
    assert_eq!(identity_choices(&kit).len(), 1);
    assert_eq!(identity_names(&kit), vec!["trainer".to_owned()]);

    let (done, ok) = training_write(
        &mut kit,
        &password,
        "Identity",
        50,
        Spend::CreateIdentity {
            name: Some(NEW.into()),
            top_up: 500_000,
        },
    );
    assert!(ok, "creating the identity failed: {done}");
    wait_for_core(&mut kit, "the named identity chosen", |kit| {
        identity_names(kit) == vec![NEW.to_owned()] && identity_choices(kit).len() == 2
    });
    let trainee = choice_named(&kit, NEW).expect("the new identity");
    assert_eq!(trainee.slot, 1);
    assert_eq!(
        trainee.credits,
        Some(512_000),
        "the top-up plus what the name leaves of its margin"
    );
    let wallet = open_training_wallet(&kit);
    assert_eq!(wallet.balances.credits, 512_000);
    assert_eq!(wallet.balances.all_credits, 5_512_000);
    assert!(wallet.unfinished_identity.is_none());
    assert!(wallet.unfinished_top_up.is_none());

    // The first identity is still there and can be chosen back: the choice is the wallet's,
    // not the last creation's.
    let trainer = choice_named(&kit, "trainer").expect("the seeded identity");
    assert_eq!(trainer.credits, Some(5_000_000));
    kit.state().core.send(Command::ChooseIdentity {
        id: trainer.id.clone(),
    });
    wait_for_core(&mut kit, "the trainer chosen again", |kit| {
        identity_names(kit) == vec!["trainer".to_owned()]
    });
    assert_eq!(open_training_wallet(&kit).balances.credits, 5_000_000);
    kit.state().core.send(Command::ChooseIdentity {
        id: trainee.id.clone(),
    });
    wait_for_core(&mut kit, "the new identity chosen again", |kit| {
        identity_names(kit) == vec![NEW.to_owned()]
    });
    // The choice is the interface's to keep: it saves after the frame that shows it.
    kit.run_steps(2);
    close_demo(kit, &scenario);

    // The store keeps both identities, their credits and the chosen one.
    let mut reopened = filled_form(&dir, "confirmed", &password, false);
    wait_for_core(&mut reopened, "the kept identities", |kit| {
        identity_choices(kit).len() == 2
    });
    assert_eq!(identity_names(&reopened), vec![NEW.to_owned()]);
    assert_eq!(open_training_wallet(&reopened).balances.credits, 512_000);
    assert_eq!(
        open_training_wallet(&reopened).balances.all_credits,
        5_512_000
    );
    close_demo(reopened, &scenario);
    std::fs::remove_dir_all(dir).unwrap();
}

/// Stage 3.3: a top-up is a real Core lock whose amount reaches the identity whole and stays
/// after a restart.
#[test]
fn training_identity_top_up_is_paid_and_kept() {
    use evolite_api::Spend;

    let _turn = take_turn();
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "evolite-identity-top-up-{}-{nonce}",
        std::process::id()
    ));
    std::fs::create_dir(&dir).unwrap();
    let profile = dir.join("interactive-demo");
    let scenario = profile.join("training-confirmed");
    let password = zeroize::Zeroizing::new(format!("Demo-{nonce}-a9!"));

    let mut kit = filled_form(&dir, "confirmed", &password, true);
    assert_eq!(identity_names(&kit), vec!["trainer".to_owned()]);
    assert_eq!(open_training_wallet(&kit).balances.credits, 5_000_000);

    let (done, ok) = training_write(
        &mut kit,
        &password,
        "TopUp",
        51,
        Spend::TopUpIdentity { amount: 250_000 },
    );
    assert!(ok, "topping the identity up failed: {done}");
    wait_for_core(&mut kit, "the topped-up credits", |kit| {
        open_training_wallet(kit).balances.credits == 5_250_000
    });
    assert_eq!(
        choice_named(&kit, "trainer")
            .expect("the seeded identity")
            .credits,
        Some(5_250_000)
    );
    assert!(open_training_wallet(&kit).unfinished_top_up.is_none());
    close_demo(kit, &scenario);

    // The charged lock and its credits are the store's, not a screen's.
    let mut reopened = filled_form(&dir, "confirmed", &password, false);
    wait_for_core(&mut reopened, "the kept top-up", |kit| {
        open_training_wallet(kit).balances.credits == 5_250_000
    });
    assert_eq!(
        choice_named(&reopened, "trainer")
            .expect("the seeded identity")
            .credits,
        Some(5_250_000)
    );
    assert!(open_training_wallet(&reopened).unfinished_top_up.is_none());
    close_demo(reopened, &scenario);
    std::fs::remove_dir_all(dir).unwrap();
}

/// Stage 3.3: an identity may be made without a name; its credits are the top-up alone and it
/// stays after a restart.
#[test]
fn training_identity_can_be_made_without_a_name() {
    use evolite_api::Spend;

    let _turn = take_turn();
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "evolite-identity-unnamed-{}-{nonce}",
        std::process::id()
    ));
    std::fs::create_dir(&dir).unwrap();
    let profile = dir.join("interactive-demo");
    let scenario = profile.join("training-confirmed");
    let password = zeroize::Zeroizing::new(format!("Demo-{nonce}-a9!"));

    let mut kit = filled_form(&dir, "confirmed", &password, true);
    let (done, ok) = training_write(
        &mut kit,
        &password,
        "Identity",
        52,
        Spend::CreateIdentity {
            name: None,
            top_up: 400_000,
        },
    );
    assert!(ok, "creating the unnamed identity failed: {done}");
    wait_for_core(&mut kit, "the unnamed identity chosen", |kit| {
        identity_choices(kit).len() == 2
            && open_training_wallet(kit)
                .identity
                .as_ref()
                .is_some_and(|identity| identity.slot == 1)
    });
    assert!(identity_names(&kit).is_empty(), "no name was asked for");
    let made = identity_choices(&kit)
        .into_iter()
        .find(|choice| choice.slot == 1)
        .expect("the new identity");
    assert_eq!(made.name, None);
    assert_eq!(made.credits, Some(400_000));
    assert_eq!(open_training_wallet(&kit).balances.credits, 400_000);
    assert!(open_training_wallet(&kit).unfinished_identity.is_none());
    // The choice is the interface's to keep: it saves after the frame that shows it.
    kit.run_steps(2);
    close_demo(kit, &scenario);

    let mut reopened = filled_form(&dir, "confirmed", &password, false);
    wait_for_core(&mut reopened, "the kept unnamed identity", |kit| {
        identity_choices(kit).len() == 2
    });
    assert_eq!(open_training_wallet(&reopened).balances.credits, 400_000);
    assert!(identity_names(&reopened).is_empty());
    assert!(
        open_training_wallet(&reopened)
            .unfinished_identity
            .is_none()
    );
    close_demo(reopened, &scenario);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn invalid_receipts_cannot_finish_a_creation_or_a_top_up() {
    use evolite_api::Spend;
    let _turn = take_turn();
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    for (what, op, resume, field) in [
        (
            "Identity",
            Spend::CreateIdentity {
                name: None,
                top_up: 300_000,
            },
            Spend::ResumeIdentity,
            "creations",
        ),
        (
            "TopUp",
            Spend::TopUpIdentity { amount: 250_000 },
            Spend::ResumeTopUp,
            "top_ups",
        ),
    ] {
        let dir = std::env::temp_dir().join(format!(
            "evolite-invalid-lock-{}-{nonce}-{field}",
            std::process::id()
        ));
        std::fs::create_dir(&dir).unwrap();
        let scenario = dir.join("interactive-demo/training-invalid");
        let password = zeroize::Zeroizing::new(format!("Demo-{nonce}-a9!"));
        let mut kit = filled_form(&dir, "invalid", &password, true);
        let (_, ok) = training_write(&mut kit, &password, what, 65, op);
        assert!(!ok);
        close_demo(kit, &scenario);
        let mut pending = training_pending(&scenario);
        pending[field][0]["sent"] = (field == "creations").into();
        save_training_pending(&scenario, &pending);
        let mut kit = filled_form(&dir, "invalid", &password, false);
        wait_for_core(&mut kit, "the stopped operation", |kit| {
            let wallet = open_training_wallet(kit);
            wallet.unfinished_top_up.is_some() || wallet.unfinished_identity.is_some()
        });
        let before = open_training_wallet(&kit).balances.core;
        let (_, ok) = training_write(&mut kit, &password, what, 66, resume);
        assert!(!ok);
        assert_eq!(identity_choices(&kit).len(), 1);
        assert_eq!(open_training_wallet(&kit).balances.credits, 5_000_000);
        assert_eq!(open_training_wallet(&kit).balances.core, before);
        assert_eq!(training_pending(&scenario)[field], pending[field]);
        close_demo(kit, &scenario);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

/// Stage 3.3: a creation whose answer is lost keeps its lock; «Continue» makes the identity
/// from that same lock, with no new money, and it is still there after a restart.
#[test]
fn unknown_identity_creation_is_finished_by_resume() {
    use evolite_api::Spend;

    let _turn = take_turn();
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "evolite-identity-resume-{}-{nonce}",
        std::process::id()
    ));
    std::fs::create_dir(&dir).unwrap();
    let profile = dir.join("interactive-demo");
    let scenario = profile.join("training-unknown");
    let password = zeroize::Zeroizing::new(format!("Demo-{nonce}-a9!"));

    let mut kit = filled_form(&dir, "unknown", &password, true);
    assert_eq!(identity_choices(&kit).len(), 1);
    let core_before = open_training_wallet(&kit).balances.core;

    let (done, ok) = training_write(
        &mut kit,
        &password,
        "Identity",
        53,
        Spend::CreateIdentity {
            name: None,
            top_up: 300_000,
        },
    );
    assert!(!ok, "the lost creation must not look done: {done}");
    assert!(
        done.contains("Timeout waiting"),
        "the lost creation's answer: {done}"
    );
    wait_for_core(&mut kit, "the stopped identity", |kit| {
        open_training_wallet(kit).unfinished_identity.is_some() && identity_choices(kit).len() == 1
    });
    let unfinished = open_training_wallet(&kit)
        .unfinished_identity
        .clone()
        .expect("the stopped identity's lock");
    assert_eq!(unfinished.locked, Some(475_000), "the creation and its fee");
    let core_locked = open_training_wallet(&kit).balances.core;
    assert!(
        core_locked <= core_before,
        "the lock took the wallet's Core money"
    );

    let (done, ok) = training_write(&mut kit, &password, "Identity", 54, Spend::ResumeIdentity);
    assert!(ok, "finishing the identity failed: {done}");
    wait_for_core(&mut kit, "the finished identity", |kit| {
        identity_choices(kit).len() == 2 && open_training_wallet(kit).unfinished_identity.is_none()
    });
    let made = identity_choices(&kit)
        .into_iter()
        .find(|choice| choice.slot == 1)
        .expect("the finished identity");
    assert_eq!(made.name, None);
    assert_eq!(made.credits, Some(300_000));
    assert!(identity_names(&kit).is_empty());
    assert_eq!(
        open_training_wallet(&kit).balances.core,
        core_locked,
        "finishing the identity must not lock new coins"
    );
    // The choice is the interface's to keep: it saves after the frame that shows it.
    kit.run_steps(2);
    close_demo(kit, &scenario);

    // The identity made by «Continue» is the store's and stays after a restart.
    let mut reopened = filled_form(&dir, "unknown", &password, false);
    wait_for_core(&mut reopened, "the kept resumed identity", |kit| {
        identity_choices(kit).len() == 2
    });
    assert_eq!(open_training_wallet(&reopened).balances.credits, 300_000);
    assert!(
        open_training_wallet(&reopened)
            .unfinished_identity
            .is_none()
    );
    close_demo(reopened, &scenario);
    std::fs::remove_dir_all(dir).unwrap();
}

/// Stage 3.3: a top-up whose answer is lost keeps its lock; «Continue» credits the identity
/// from that same lock, with no new money, and the credits are still there after a restart.
#[allow(
    clippy::too_many_lines,
    reason = "one walk through a stopped top-up: before and after the store, an intermediate top-up and a restart"
)]
#[test]
fn unknown_identity_top_up_is_finished_by_resume() {
    use evolite_api::Spend;

    let _turn = take_turn();
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "evolite-top-up-resume-{}-{nonce}",
        std::process::id()
    ));
    std::fs::create_dir(&dir).unwrap();
    let profile = dir.join("interactive-demo");
    let scenario = profile.join("training-unknown");
    let password = zeroize::Zeroizing::new(format!("Demo-{nonce}-a9!"));

    let mut kit = filled_form(&dir, "unknown", &password, true);
    let core_before = open_training_wallet(&kit).balances.core;
    assert_eq!(open_training_wallet(&kit).balances.credits, 5_000_000);

    let (done, ok) = training_write(
        &mut kit,
        &password,
        "TopUp",
        57,
        Spend::TopUpIdentity { amount: 250_000 },
    );
    assert!(!ok, "the lost top-up must not look done: {done}");
    assert!(
        done.contains("Timeout waiting"),
        "the lost top-up's answer: {done}"
    );
    wait_for_core(&mut kit, "the stopped top-up", |kit| {
        open_training_wallet(kit).unfinished_top_up.is_some()
    });
    let unfinished = open_training_wallet(&kit)
        .unfinished_top_up
        .expect("the stopped top-up's lock");
    assert_eq!(unfinished.locked, 260_000, "the amount and its fee");
    let core_locked = open_training_wallet(&kit).balances.core;
    assert!(
        core_locked <= core_before,
        "the lock took the wallet's Core money"
    );
    assert_eq!(
        open_training_wallet(&kit).balances.credits,
        5_000_000,
        "a lost top-up credits nothing"
    );

    // A cut between the mark and the store: `pending.json` is edited the way such a cut
    // would leave it. The mark names a store that never landed, so «Continue» still owes
    // the credits and must add them once.
    {
        let mut pending = training_pending(&scenario);
        pending["top_ups"][0]["credited"] = true.into();
        pending["top_ups"][0]["after"] = 5_250_000_000_u64.into();
        pending["top_ups"][0]["applied_height"] = 9_000_000_000_000_000_000_u64.into();
        pending["top_ups"][0]["applied_at"] = 9_000_000_000_000_000_000_u64.into();
        save_training_pending(&scenario, &pending);
    }
    close_demo(kit, &scenario);

    // A wallet-side sent mark alone is not evidence. A missing receipt and a receipt
    // naming another output must both leave the lock pending, even after reopening.
    let receipts = scenario.join("accepted-locks.json");
    let accepted = std::fs::read(&receipts).unwrap();
    let wrong_amount = serde_json::from_slice::<std::collections::BTreeMap<String, u64>>(&accepted)
        .unwrap()
        .into_iter()
        .map(|(point, amount)| (point, amount + 1))
        .collect::<std::collections::BTreeMap<_, _>>();
    let wrong_amount = serde_json::to_vec(&wrong_amount).unwrap();
    for missing in [b"{}".as_slice(), br#"{"another:0":260000}"#, &wrong_amount] {
        std::fs::write(&receipts, missing).unwrap();
        let mut kit = filled_form(&dir, "unknown", &password, false);
        wait_for_core(&mut kit, "the unconfirmed lock", |kit| {
            open_training_wallet(kit).unfinished_top_up.is_some()
        });
        let (_, ok) = training_write(&mut kit, &password, "TopUp", 63, Spend::ResumeTopUp);
        assert!(!ok);
        // The snapshot during the spend hides the lock. The completion event
        // and the refreshed snapshot can reach the form on different frames.
        wait_for_core(
            &mut kit,
            "the lock still pending after the refusal",
            |kit| open_training_wallet(kit).unfinished_top_up.is_some(),
        );
        assert_eq!(open_training_wallet(&kit).balances.credits, 5_000_000);
        assert_eq!(training_pending(&scenario)["top_ups"][0]["done"], false);
        close_demo(kit, &scenario);
    }
    std::fs::write(&receipts, accepted).unwrap();
    // A cut after peer acceptance, before persisting the sent bit, must never
    // require another broadcast.
    let mut pending = training_pending(&scenario);
    pending["top_ups"][0]["sent"] = false.into();
    save_training_pending(&scenario, &pending);

    // The mark landed, the store did not: the same lock is credited now, once.
    let mut kit = filled_form(&dir, "unknown", &password, false);
    wait_for_core(&mut kit, "the stopped top-up kept", |kit| {
        open_training_wallet(kit).unfinished_top_up.is_some()
    });
    let core_after_reopen = open_training_wallet(&kit).balances.core;
    let (done, ok) = training_write(&mut kit, &password, "TopUp", 58, Spend::ResumeTopUp);
    assert!(ok, "finishing the top-up failed: {done}");
    wait_for_core(&mut kit, "the finished top-up", |kit| {
        open_training_wallet(kit).balances.credits == 5_250_000
            && open_training_wallet(kit).unfinished_top_up.is_none()
    });
    assert_eq!(
        open_training_wallet(&kit).balances.core,
        core_after_reopen,
        "finishing the top-up must not lock new coins"
    );
    // The store named by the mark is the balance's last record: the record is kept, marked
    // done, with the outpoint and the change it made.
    let finished_record = {
        let pending = training_pending(&scenario);
        let record = pending["top_ups"][0].clone();
        assert_eq!(record["done"].as_bool(), Some(true));
        assert_eq!(record["after"].as_u64(), Some(5_250_000_000));
        record
    };
    close_demo(kit, &scenario);

    // The store landed, the record was left: the same record is completed without crediting
    // the lock again.
    let mut left = finished_record.clone();
    left["done"] = false.into();
    let mut pending = training_pending(&scenario);
    pending["top_ups"] = serde_json::Value::Array(vec![left]);
    save_training_pending(&scenario, &pending);
    let mut kit = filled_form(&dir, "unknown", &password, false);
    wait_for_core(&mut kit, "the left top-up record", |kit| {
        open_training_wallet(kit).unfinished_top_up.is_some()
    });
    let (done, ok) = training_write(&mut kit, &password, "TopUp", 59, Spend::ResumeTopUp);
    assert!(ok, "completing the left record failed: {done}");
    wait_for_core(&mut kit, "the left record kept", |kit| {
        open_training_wallet(kit).unfinished_top_up.is_none()
    });
    assert_eq!(
        open_training_wallet(&kit).balances.credits,
        5_250_000,
        "a left record must not credit the lock twice"
    );
    close_demo(kit, &scenario);

    // An intermediate operation: a second top-up stores a newer balance and watermark, so
    // the first record no longer names the last store. Whether it or the second lock brought
    // the credits cannot be told; the record is kept for a check, not offered again, and the
    // balance is not touched.
    let mut kit = filled_form(&dir, "unknown", &password, false);
    wait_for_core(&mut kit, "the wallet of the second top-up", |kit| {
        open_training_wallet(kit).unfinished_top_up.is_none()
    });
    let (done, ok) = training_write(
        &mut kit,
        &password,
        "TopUp",
        60,
        Spend::TopUpIdentity { amount: 250_000 },
    );
    assert!(!ok, "the lost second top-up must not look done: {done}");
    wait_for_core(&mut kit, "the stopped second top-up", |kit| {
        open_training_wallet(kit).unfinished_top_up.is_some()
    });
    let (done, ok) = training_write(&mut kit, &password, "TopUp", 61, Spend::ResumeTopUp);
    assert!(ok, "finishing the second top-up failed: {done}");
    wait_for_core(&mut kit, "the second top-up finished", |kit| {
        open_training_wallet(kit).balances.credits == 5_500_000
            && open_training_wallet(kit).unfinished_top_up.is_none()
    });
    // The first record is left as if the run was cut before its completion, and the second
    // top-up's store came after its mark.
    let mut pending = training_pending(&scenario);
    let records = pending["top_ups"].as_array().expect("the top-up records");
    assert_eq!(records.len(), 2);
    pending["top_ups"][0]["done"] = false.into();
    save_training_pending(&scenario, &pending);
    close_demo(kit, &scenario);

    let mut kit = filled_form(&dir, "unknown", &password, false);
    wait_for_core(&mut kit, "the first record left", |kit| {
        open_training_wallet(kit).unfinished_top_up.is_some()
    });
    let (done, ok) = training_write(&mut kit, &password, "TopUp", 62, Spend::ResumeTopUp);
    assert!(!ok, "an unattributable record must not look done: {done}");
    assert!(
        done.contains("cannot be confirmed"),
        "the unattributable record's answer: {done}"
    );
    assert_eq!(
        open_training_wallet(&kit).balances.credits,
        5_500_000,
        "an unattributable record must not credit the lock again"
    );
    let kept = training_pending(&scenario);
    assert_eq!(
        kept["top_ups"][0]["done"].as_bool(),
        Some(true),
        "the record is kept and no longer offered"
    );
    close_demo(kit, &scenario);

    // A legacy mark cannot prove a second credit is owed, even when the balance
    // has returned to its value before the lock.
    let mut pending = training_pending(&scenario);
    std::fs::remove_file(scenario.join("accepted-locks.json")).unwrap();
    let legacy = &mut pending["top_ups"][0];
    legacy["done"] = false.into();
    legacy["before"] = 5_500_000_000_u64.into();
    for field in ["applied_height", "applied_at", "after"] {
        legacy.as_object_mut().unwrap().remove(field);
    }
    save_training_pending(&scenario, &pending);
    let mut kit = filled_form(&dir, "unknown", &password, false);
    wait_for_core(&mut kit, "the legacy record", |kit| {
        open_training_wallet(kit).unfinished_top_up.is_some()
    });
    let (done, ok) = training_write(&mut kit, &password, "TopUp", 64, Spend::ResumeTopUp);
    assert!(!ok && done.contains("cannot be confirmed"));
    assert_eq!(open_training_wallet(&kit).balances.credits, 5_500_000);
    assert_eq!(training_pending(&scenario)["top_ups"][0]["done"], true);
    close_demo(kit, &scenario);

    // The credits are the store's and stay after a restart; the kept record is not offered.
    let mut reopened = filled_form(&dir, "unknown", &password, false);
    wait_for_core(&mut reopened, "the kept resumed top-up", |kit| {
        open_training_wallet(kit).balances.credits == 5_500_000
    });
    assert!(open_training_wallet(&reopened).unfinished_top_up.is_none());
    close_demo(reopened, &scenario);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_training_wallet_refuses_backup_and_key_export_without_leaving_a_waiter() {
    use evolite_api::{Command, CoreError, Event, Password};
    let _turn = take_turn();
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "evolite-training-refusal-{}-{nonce}",
        std::process::id()
    ));
    std::fs::create_dir(&dir).unwrap();
    let password = zeroize::Zeroizing::new(format!("Demo-{nonce}-a9!"));
    let mut kit = filled_form(&dir, "confirmed", &password, true);
    let id = open_training_wallet(&kit)
        .identity
        .as_ref()
        .unwrap()
        .id
        .clone();
    kit.state_mut().screen = crate::screens::Screen::Settings;
    kit.state_mut().settings.section = crate::screens::settings::Section::Backup;
    kit.set_size(egui::vec2(1024.0, 1600.0));
    kit.run_steps(3);
    let file = dir.join("absent.evbackup");
    for label in [
        "Save a backup file…",
        "Restore from a file…",
        "Save a backup file…",
    ] {
        kit.state_mut().settings.backup_file.said = None;
        crate::backup_file::test_pick(Some(file.clone()));
        button(&kit, label).click();
        wait_for_core(&mut kit, "the training backup refusal", |kit| {
            let state = &kit.state().settings.backup_file;
            state.waiting.is_none()
                && state.said.as_ref().is_some_and(|(ok, text)| {
                    !ok && text.contains("unavailable in the training wallet")
                })
        });
        assert!(!file.exists());
        assert_eq!(open_training_wallet(&kit).identity.as_ref().unwrap().id, id);
    }
    for _ in 0..2 {
        let core = &kit.state().core;
        core.send(Command::RevealIdentityKey {
            identity: id.clone(),
            key_id: 0,
            password: Password::new(password.to_string()),
        });
        let result = wait_for_core_event(core, |event| match event {
            Event::IdentityKeyRevealed(answer) => Some(answer),
            _ => None,
        });
        assert!(matches!(result, Err(CoreError::NotAvailable(_))));
    }
    close_demo(kit, &dir.join("interactive-demo/training-confirmed"));
    std::fs::remove_dir_all(dir).unwrap();
}

/// The training core refuses to delete its wallet with an answer, so the dialog stops
/// waiting, says why, can be closed, and the wallet stays open.
#[test]
fn the_training_wallet_refuses_deletion_and_keeps_its_data() {
    let _turn = take_turn();
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "evolite-delete-training-{}-{nonce}",
        std::process::id()
    ));
    std::fs::create_dir(&dir).unwrap();
    let password = zeroize::Zeroizing::new(format!("Demo-{nonce}-a9!"));

    let mut kit = filled_form(&dir, "unknown", &password, true);
    wait_for_core(&mut kit, "the training wallet", |kit| {
        open_training_wallet(kit).balances.credits == 5_000_000
    });
    // Settings → Wallets, as the sidebar's gear opens it.
    kit.state_mut().screen = crate::screens::Screen::Settings;
    kit.state_mut().settings.section = crate::screens::settings::Section::Wallets;
    kit.run_steps(3);
    button(&kit, "More").click();
    kit.run_steps(2);
    button(&kit, "Delete from this computer").click();
    kit.run_steps(2);
    wait_for_core(&mut kit, "the deletion dialog", |kit| {
        has_text(kit, "Type “delete”")
    });

    kit.query_all_by_role(Role::PasswordInput)
        .last()
        .expect("the password field")
        .click();
    kit.run_steps(1);
    kit.query_all_by_role(Role::PasswordInput)
        .last()
        .expect("the password field")
        .type_text(password.as_str());
    kit.run_steps(1);
    kit.query_all_by_role(Role::TextInput)
        .last()
        .expect("the word field")
        .click();
    kit.run_steps(1);
    kit.query_all_by_role(Role::TextInput)
        .last()
        .expect("the word field")
        .type_text("delete");
    kit.run_steps(1);
    kit.get_by_role_and_label(Role::CheckBox, "The phrase is written down and checked")
        .click();
    kit.run_steps(2);
    assert!(
        !button(&kit, "Delete from the computer")
            .accesskit_node()
            .is_disabled(),
        "the word, the password and the phrase are there"
    );
    button(&kit, "Delete from the computer").click();
    wait_for_core(&mut kit, "the refusal", |kit| {
        has_words(kit, "cannot be deleted here")
    });
    kit.run_steps(3);
    assert!(
        kit.state().settings.delete.is_some(),
        "the dialog stays with the refusal"
    );
    // Cancel closes the dialog; the wallet and its credits are untouched.
    kit.query_all_by_role_and_label(Role::Button, "Cancel")
        .last()
        .expect("«Cancel»")
        .click();
    kit.run_steps(3);
    assert!(
        kit.state().settings.delete.is_none(),
        "Cancel closes the dialog"
    );
    assert_eq!(open_training_wallet(&kit).balances.credits, 5_000_000);
    assert_eq!(kit.state().screen, crate::screens::Screen::Settings);
    close_demo(kit, &dir.join("interactive-demo").join("training-unknown"));
    std::fs::remove_dir_all(dir).unwrap();
}

fn check_training_names_taken(kit: &Kit, label: &str) {
    kit.state().core.send(evolite_api::Command::CheckName {
        label: label.into(),
    });
    let taken = wait_for_core_event(&kit.state().core, |event| match event {
        evolite_api::Event::NameChecked {
            label: asked,
            result,
        } if asked == label => Some(result),
        _ => None,
    });
    assert_eq!(taken, Ok(evolite_api::NameCheck::Taken));
}

#[test]
fn confirmed_credit_demo_shows_one_completed_transfer() {
    run_credit_demo("confirmed");
}

#[test]
fn unknown_credit_demo_refuses_a_second_payment() {
    run_credit_demo("unknown");
}

#[test]
fn invalid_credit_demo_signature_never_completes_the_transfer() {
    run_credit_demo("invalid");
}

#[test]
fn confirmed_send_many_pays_two_recipients() {
    run_many_demo("many", true);
}

#[test]
fn unknown_send_many_keeps_the_paid_input_reserved() {
    run_many_demo("many-unknown", false);
}
