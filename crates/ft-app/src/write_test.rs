//! Проверка записи на живой очереди.
//!
//! Проходит полный цикл: создание задачи, смена статуса, комментарий, правка
//! полей, закрытие. Запись ограничена одной очередью, поэтому задеть соседние
//! невозможно даже при ошибке в коде.

use std::error::Error;

use ft_api::{
    Credentials, IssuePatch, NewIssue, OrgKind, Organization, Token, TrackerClient, TrackerWriter,
    UreqTransport, WriteAccess,
};
use ft_core::{Issue, IssueKey, Transition};

use crate::args::WriteTestArgs;
use crate::smoke::TOKEN_ENV;

const SUMMARY: &str = "FASTTRACKER-TEST: проверка клиента";
const DESCRIPTION: &str =
    "Техническая задача. Создана клиентом FastTracker для проверки записи. Можно закрыть.";
const COMMENT: &str = "Проверка комментария из FastTracker.";
const EDITED_SUMMARY: &str = "FASTTRACKER-TEST: проверка клиента (изменено)";

pub fn run(args: &WriteTestArgs) -> Result<(), Box<dyn Error>> {
    let token = std::env::var(TOKEN_ENV)
        .map_err(|_| format!("не задана переменная окружения {TOKEN_ENV}"))?;

    let organization = match args.kind {
        OrgKind::Cloud => Organization::cloud(&args.org),
        OrgKind::Yandex360 => Organization::yandex360(&args.org),
    };

    let client = TrackerClient::new(
        UreqTransport::new(),
        Credentials::new(Token::new(token), organization),
    );
    let writer = TrackerWriter::new(&client, WriteAccess::for_queues([args.queue.clone()]));

    println!("Очередь: {}", args.queue);
    println!(
        "Разрешённые очереди: {:?}",
        writer
            .access()
            .scope()
            .map(|scope| scope.queues().to_vec())
            .unwrap_or_default()
    );

    let issue = match &args.key {
        Some(key) => {
            let existing = IssueKey::parse(key)?;
            let issue = writer.client().issue(&existing)?;
            println!(
                "\nРаботаю с существующей задачей: {} — {}",
                issue.key, issue.summary
            );
            println!("   статус: {}", issue.status.display);
            issue
        }
        None => {
            let created = writer.create_issue(
                &NewIssue::new(args.queue.clone(), SUMMARY).description(DESCRIPTION),
            )?;
            println!("\n1. Задача создана: {} — {}", created.key, created.summary);
            println!("   статус: {}", created.status.display);
            created
        }
    };

    let key = issue.key.clone();
    change_status(&writer, &key, &issue)?;
    comment(&writer, &key)?;
    edit(&writer, &key)?;
    close(&writer, &key)?;

    let final_issue = writer.client().issue(&key)?;
    println!(
        "\nИтог: {} в статусе «{}»",
        final_issue.key, final_issue.status.display
    );
    println!("Ссылка: {}", final_issue.web_url());

    Ok(())
}

fn change_status(
    writer: &TrackerWriter<UreqTransport>,
    key: &IssueKey,
    current: &Issue,
) -> Result<(), Box<dyn Error>> {
    let transitions = writer.client().transitions(key)?;
    println!("\n2. Доступные переходы: {}", transitions.len());

    let next = pick_forward(&transitions, &current.status.key);
    match next {
        Some(transition) => {
            writer.execute_transition(key, &transition.id)?;
            let after = writer.client().issue(key)?;
            println!(
                "   выполнен переход «{}» → статус «{}»",
                transition.display, after.status.display
            );
        }
        None => println!("   подходящего перехода нет"),
    }
    Ok(())
}

fn comment(writer: &TrackerWriter<UreqTransport>, key: &IssueKey) -> Result<(), Box<dyn Error>> {
    let added = writer.add_comment(key, COMMENT)?;
    println!("\n3. Комментарий добавлен, id {}", added.id);
    Ok(())
}

fn edit(writer: &TrackerWriter<UreqTransport>, key: &IssueKey) -> Result<(), Box<dyn Error>> {
    let updated = writer.update_issue(
        key,
        &IssuePatch::new()
            .summary(EDITED_SUMMARY)
            .description("Описание обновлено проверкой FastTracker."),
    )?;
    println!("\n4. Поля обновлены: {}", updated.summary);
    Ok(())
}

fn close(writer: &TrackerWriter<UreqTransport>, key: &IssueKey) -> Result<(), Box<dyn Error>> {
    // После смены статуса набор переходов меняется, поэтому запрашиваем заново.
    let transitions = writer.client().transitions(key)?;
    let closed = transitions
        .iter()
        .find(|transition| transition.to_status_key == "closed");

    match closed {
        Some(transition) => {
            // Экран закрытия требует резолюцию — без неё Трекер отвечает 422.
            let fields = serde_json::json!({ "resolution": "fixed" });
            writer.execute_transition_with(key, &transition.id, &fields)?;
            let after = writer.client().issue(key)?;
            println!("\n5. Задача закрыта: статус «{}»", after.status.display);
        }
        None => println!("\n5. Перехода в «Закрыто» нет, задача осталась открытой"),
    }
    Ok(())
}

/// Первый переход, который ведёт не в текущий статус и не в закрытие.
fn pick_forward<'a>(transitions: &'a [Transition], current: &str) -> Option<&'a Transition> {
    transitions.iter().find(|transition| {
        transition.to_status_key != current && transition.to_status_key != "closed"
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn transition(id: &str, to: &str) -> Transition {
        Transition {
            id: id.to_owned(),
            display: to.to_owned(),
            to_status_key: to.to_owned(),
            to_status_display: to.to_owned(),
        }
    }

    #[test]
    fn picks_transition_out_of_current_status() {
        let transitions = vec![
            transition("start", "open"),
            transition("done", "closed"),
            transition("work", "inProgress"),
        ];
        let picked = pick_forward(&transitions, "open").expect("переход есть");
        assert_eq!(picked.id, "work");
    }

    #[test]
    fn skips_closing_transition() {
        let transitions = vec![transition("done", "closed")];
        assert!(pick_forward(&transitions, "open").is_none());
    }

    #[test]
    fn returns_none_when_only_current_status_available() {
        let transitions = vec![transition("same", "open")];
        assert!(pick_forward(&transitions, "open").is_none());
    }
}
