//! Разбор аргументов командной строки.

use ft_api::OrgKind;

/// Параметры диагностического запуска: одна организация и одна доска.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SmokeArgs {
    pub org: String,
    pub kind: OrgKind,
    pub board: u64,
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

/// Разбирает аргументы команды `smoke`.
///
/// Формат: `--org <id> [--kind 360|cloud] --board <id>`.
pub fn parse_smoke(args: &[String]) -> Result<SmokeArgs, String> {
    let mut org: Option<String> = None;
    let mut kind: Option<OrgKind> = None;
    let mut board: Option<u64> = None;

    let mut index = 0;
    while index < args.len() {
        let flag = args[index].as_str();
        let value = args
            .get(index + 1)
            .ok_or_else(|| format!("после {flag} нужно значение"))?;

        match flag {
            "--org" => org = Some(value.clone()),
            "--board" => {
                board = Some(
                    value
                        .parse()
                        .map_err(|_| format!("--board ожидает число, получено {value}"))?,
                )
            }
            "--kind" => {
                kind = Some(match value.as_str() {
                    "360" | "yandex360" => OrgKind::Yandex360,
                    "cloud" => OrgKind::Cloud,
                    other => {
                        return Err(format!("--kind понимает 360 или cloud, получено {other}"))
                    }
                })
            }
            other => return Err(format!("неизвестный аргумент: {other}")),
        }

        index += 2;
    }

    let org = org.ok_or("не указана организация: --org <идентификатор>")?;
    let board = board.ok_or("не указана доска: --board <номер>")?;

    Ok(SmokeArgs {
        kind: kind.unwrap_or_else(|| SmokeArgs::infer_kind(&org)),
        org,
        board,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn parses_required_flags() {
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
}
