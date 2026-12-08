//! Разбор аргументов командной строки.

use ft_api::OrgKind;

/// Параметры диагностического чтения доски.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SmokeArgs {
    pub org: String,
    pub kind: OrgKind,
    pub board: u64,
    /// Запрос на языке Трекера; по умолчанию — задачи текущего пользователя.
    pub query: Option<String>,
}

/// Параметры проверки записи: организация и одна разрешённая очередь.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WriteTestArgs {
    pub org: String,
    pub kind: OrgKind,
    pub queue: String,
    /// Готовая задача: если задана, цикл выполняется на ней, а не на новой.
    pub key: Option<String>,
}

impl SmokeArgs {
    /// Вид организации угадывается по форме идентификатора.
    ///
    /// Облачные организации Яндекса имеют вид `bpf...`, организации
    /// Яндекс 360 — числовой идентификатор.
    pub fn infer_kind(org: &str) -> OrgKind {
        if org.starts_with("bpf") {
            OrgKind::Cloud
        } else {
            OrgKind::Yandex360
        }
    }
}

/// Раскладывает `--флаг значение` в пары.
fn flags(args: &[String]) -> Result<Vec<(String, String)>, String> {
    let mut result = Vec::new();
    let mut index = 0;

    while index < args.len() {
        let flag = &args[index];
        if !flag.starts_with("--") {
            return Err(format!("ожидался флаг вида --имя, получено {flag}"));
        }
        let value = args
            .get(index + 1)
            .ok_or_else(|| format!("после {flag} нужно значение"))?;
        result.push((flag.clone(), value.clone()));
        index += 2;
    }

    Ok(result)
}

fn take(flags: &mut Vec<(String, String)>, name: &str) -> Option<String> {
    let position = flags.iter().position(|(flag, _)| flag == name)?;
    Some(flags.remove(position).1)
}

fn kind_of(flags: &mut Vec<(String, String)>, org: &str) -> Result<OrgKind, String> {
    match take(flags, "--kind").as_deref() {
        None => Ok(SmokeArgs::infer_kind(org)),
        Some("360" | "yandex360") => Ok(OrgKind::Yandex360),
        Some("cloud") => Ok(OrgKind::Cloud),
        Some(other) => Err(format!("--kind понимает 360 или cloud, получено {other}")),
    }
}

fn ensure_no_extra(flags: &[(String, String)]) -> Result<(), String> {
    match flags.first() {
        None => Ok(()),
        Some((flag, _)) => Err(format!("неизвестный аргумент: {flag}")),
    }
}

/// Разбирает аргументы команды `smoke`.
///
/// Формат: `--org <id> [--kind 360|cloud] --board <id>`.
pub fn parse_smoke(args: &[String]) -> Result<SmokeArgs, String> {
    let mut flags = flags(args)?;

    let org = take(&mut flags, "--org").ok_or("не указана организация: --org <идентификатор>")?;
    let board = take(&mut flags, "--board").ok_or("не указана доска: --board <номер>")?;
    let query = take(&mut flags, "--query");
    let kind = kind_of(&mut flags, &org)?;
    ensure_no_extra(&flags)?;

    Ok(SmokeArgs {
        kind,
        org,
        query,
        board: board
            .parse()
            .map_err(|_| format!("--board ожидает число, получено {board}"))?,
    })
}

/// Разбирает аргументы команды `write-test`.
///
/// Формат: `--org <id> [--kind 360|cloud] --queue <ключ очереди>`.
pub fn parse_write_test(args: &[String]) -> Result<WriteTestArgs, String> {
    let mut flags = flags(args)?;

    let org = take(&mut flags, "--org").ok_or("не указана организация: --org <идентификатор>")?;
    let queue = take(&mut flags, "--queue").ok_or("не указана очередь: --queue <ключ>")?;
    let key = take(&mut flags, "--key");
    let kind = kind_of(&mut flags, &org)?;
    ensure_no_extra(&flags)?;

    Ok(WriteTestArgs {
        org,
        queue,
        kind,
        key,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn parses_smoke_flags() {
        let parsed =
            parse_smoke(&args(&["--org", "7730273", "--board", "5"])).expect("разбирается");
        assert_eq!(parsed.org, "7730273");
        assert_eq!(parsed.board, 5);
    }

    #[test]
    fn infers_yandex_360_from_numeric_id() {
        assert_eq!(SmokeArgs::infer_kind("7730273"), OrgKind::Yandex360);
    }

    #[test]
    fn infers_cloud_from_bpf_id() {
        assert_eq!(
            SmokeArgs::infer_kind("bpfao0mqohdbr61ib8bb"),
            OrgKind::Cloud
        );
    }

    #[test]
    fn explicit_kind_wins_over_inference() {
        let parsed = parse_smoke(&args(&[
            "--org", "7730273", "--kind", "cloud", "--board", "5",
        ]))
        .expect("разбирается");
        assert_eq!(parsed.kind, OrgKind::Cloud);
    }

    #[test]
    fn rejects_missing_org() {
        assert!(parse_smoke(&args(&["--board", "5"])).is_err());
    }

    #[test]
    fn rejects_missing_board() {
        assert!(parse_smoke(&args(&["--org", "7730273"])).is_err());
    }

    #[test]
    fn rejects_non_numeric_board() {
        assert!(parse_smoke(&args(&["--org", "1", "--board", "пять"])).is_err());
    }

    #[test]
    fn rejects_unknown_flag() {
        assert!(parse_smoke(&args(&["--org", "1", "--board", "5", "--что-то"])).is_err());
    }

    #[test]
    fn rejects_flag_without_value() {
        assert!(parse_smoke(&args(&["--org"])).is_err());
    }

    #[test]
    fn parses_write_test_flags() {
        let parsed = parse_write_test(&args(&["--org", "7730273", "--queue", "ARCHGAN"]))
            .expect("разбирается");
        assert_eq!(parsed.queue, "ARCHGAN");
        assert_eq!(parsed.kind, OrgKind::Yandex360);
    }

    #[test]
    fn write_test_requires_queue() {
        assert!(parse_write_test(&args(&["--org", "7730273"])).is_err());
    }

    #[test]
    fn write_test_accepts_existing_issue() {
        let parsed = parse_write_test(&args(&[
            "--org",
            "7730273",
            "--queue",
            "ARCHGAN",
            "--key",
            "ARCHGAN-7",
        ]))
        .expect("разбирается");
        assert_eq!(parsed.key.as_deref(), Some("ARCHGAN-7"));
    }

    #[test]
    fn write_test_rejects_extra_flags() {
        assert!(
            parse_write_test(&args(&["--org", "1", "--queue", "ARCHGAN", "--board", "5"])).is_err()
        );
    }
}
