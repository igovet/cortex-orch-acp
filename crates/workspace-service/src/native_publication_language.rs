//! Conservative English/Russian checks on authored prose at native publication.
use serde_json::Value;

const ENGLISH: &[&str] = &[
    "the", "and", "with", "for", "from", "this", "that", "you", "your", "it", "its", "we", "our",
    "is", "are", "was", "were", "have", "has", "should", "can", "could", "would", "must", "not",
    "please", "choose", "select", "continue", "verify", "review", "cannot", "before", "after",
];
const RUSSIAN: &[&str] = &[
    "и",
    "в",
    "на",
    "для",
    "из",
    "по",
    "не",
    "это",
    "этот",
    "этого",
    "что",
    "если",
    "как",
    "при",
    "или",
    "можно",
    "нужно",
    "будет",
    "вы",
    "ваш",
    "мы",
    "после",
    "перед",
    "выберите",
    "проверьте",
];

fn unquoted(mut line: &str) -> String {
    let mut prose = String::new();
    while let Some((index, marker)) = line
        .char_indices()
        .find(|(_, c)| matches!(c, '`' | '"' | '«' | '“'))
    {
        prose.push_str(&line[..index]);
        let opening = &line[index..];
        let delimiter = if marker == '`' {
            &opening[..opening.bytes().take_while(|byte| *byte == b'`').count()]
        } else {
            &opening[..marker.len_utf8()]
        };
        let closing = match marker {
            '«' => "»",
            '“' => "”",
            _ => delimiter,
        };
        let suffix = &opening[delimiter.len()..];
        let Some(end) = suffix.find(closing) else {
            prose.push_str(opening);
            return prose;
        };
        prose.push(' ');
        line = &suffix[end + closing.len()..];
    }
    prose.push_str(line);
    prose
}

fn stock_mismatch(language: &str, words: &[String]) -> bool {
    let stock: &[&[&str]] = match language {
        "en" => &[
            &["готово"],
            &["выполнено"],
            &["проверка", "завершена"],
            &["тесты", "прошли"],
            &["нужна", "помощь"],
            &["не", "получилось"],
        ],
        "ru" => &[
            &["done"],
            &["tests", "passed"],
            &["tests", "failed"],
            &["check", "complete"],
            &["need", "help"],
            &["all", "done"],
        ],
        _ => &[],
    };
    stock.iter().any(|phrase| {
        words
            .windows(phrase.len())
            .any(|part| part.iter().map(String::as_str).eq(phrase.iter().copied()))
    })
}

fn sentence_mismatch(language: &str, text: &str) -> bool {
    let (mut en, mut ru, mut en_signals, mut ru_signals) = (0usize, 0usize, 0usize, 0usize);
    let prose = unquoted(text);
    let mut words = Vec::new();
    for token in prose.split_whitespace() {
        // Punctuation may enclose a word. Embedded path, identifier or option
        // punctuation still prevents it from counting as natural-language evidence.
        let word = token.trim_matches(|c: char| {
            matches!(
                c,
                '.' | ',' | '!' | '?' | ':' | ';' | '(' | ')' | '[' | ']' | '*' | '#' | '—'
            )
        });
        if word.is_empty() {
            continue;
        }
        words.push(word.to_lowercase());
        if word.chars().all(|c| c.is_ascii_alphabetic() || c == '\'') {
            en += 1;
            en_signals += usize::from(ENGLISH.contains(&word.to_ascii_lowercase().as_str()));
        } else if word
            .chars()
            .all(|c| ('\u{0400}'..='\u{052f}').contains(&c) && c.is_alphabetic())
        {
            ru += 1;
            ru_signals += usize::from(RUSSIAN.contains(&word.to_lowercase().as_str()));
        }
    }
    if stock_mismatch(language, &words) {
        return true;
    }
    match language {
        "ru" => en >= 3 && en_signals >= 2 && ru_signals == 0 && ru * 3 < en,
        "en" => {
            (ru >= 3 && ru_signals >= 2) || (ru > en && (ru >= 3 && ru_signals >= 1 || ru >= 5))
        }
        _ => false,
    }
}

/// Reject only clearly mismatched prose. Brands, short labels, quoted or fenced
/// source material and commands are insufficient evidence for a refusal.
pub(crate) fn obvious_mismatch(language: &str, text: &str) -> bool {
    let mut fence: Option<(u8, usize)> = None;
    for raw in text.lines() {
        let line = raw.trim_start();
        let marker = line.as_bytes().first().copied();
        let count = marker
            .filter(|c| matches!(c, b'`' | b'~'))
            .map_or(0, |c| line.bytes().take_while(|b| *b == c).count());
        if let Some((mark, width)) = fence {
            if marker == Some(mark) && count >= width && line[count..].trim().is_empty() {
                fence = None;
            }
            continue;
        }
        if count >= 3 && (marker == Some(b'~') || !line[count..].contains('`')) {
            fence = marker.map(|c| (c, count));
            continue;
        }
        if raw.starts_with("    ")
            || raw.starts_with('\t')
            || line.starts_with('>')
            || (line.starts_with("<!--") && line.ends_with("-->"))
            || line.starts_with("$ ")
            || line.starts_with("./")
            || line.split_whitespace().next().is_some_and(|word| {
                matches!(
                    word,
                    "git"
                        | "cargo"
                        | "npm"
                        | "npx"
                        | "pnpm"
                        | "rustc"
                        | "docker"
                        | "curl"
                        | "bash"
                        | "sh"
                )
            })
        {
            continue;
        }
        if sentence_mismatch(language, line) {
            return true;
        }
    }
    false
}

pub(super) fn authored_language(
    db: &rusqlite::Connection,
    identity: &cortex_core::channels::Identity,
) -> cortex_core::CoreResult<&'static str> {
    if identity.role == "worker" {
        return Ok("en");
    }
    cortex_core::lifecycle::domain::task_language_tx(db, &identity.task)
}

pub(super) fn guarded(name: &str) -> bool {
    matches!(
        name,
        "user_question_request"
            | "owner_decision_retry"
            | "escalation_request"
            | "synthesis_submit"
            | "answer_submit"
            | "result_submit"
            | "write_report"
    )
}

fn mismatches(language: &str, value: &Value) -> bool {
    value
        .as_str()
        .is_some_and(|text| obvious_mismatch(language, text))
}

fn question_field(language: &str, form: &Value, prefix: &str) -> Option<String> {
    for field in ["question", "topic"] {
        if mismatches(language, &form[field]) {
            return Some(format!("{prefix}{field}"));
        }
    }
    for (index, option) in form["options"].as_array().into_iter().flatten().enumerate() {
        let field = format!("{prefix}options[{index}]");
        if mismatches(language, option) {
            return Some(field);
        }
        for key in ["label", "detail"] {
            if mismatches(language, &option[key]) {
                return Some(format!("{field}.{key}"));
            }
        }
    }
    None
}

fn item_field(language: &str, args: &Value, array: &str, fields: &[&str]) -> Option<String> {
    for (index, item) in args[array].as_array().into_iter().flatten().enumerate() {
        if fields.is_empty() && mismatches(language, item) {
            return Some(format!("{array}[{index}]"));
        }
        if let Some(field) = fields
            .iter()
            .find(|field| mismatches(language, &item[**field]))
        {
            return Some(format!("{array}[{index}].{field}"));
        }
    }
    None
}

pub(super) fn mismatch_field(language: &str, name: &str, args: &Value) -> Option<String> {
    let fields: &[&str] = match name {
        "ask_question" | "user_question_request" => {
            if let Some(field) = question_field(language, args, "") {
                return Some(field);
            }
            return args["questions"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
                .find_map(|(i, form)| question_field(language, form, &format!("questions[{i}].")));
        }
        "owner_decision_retry" => &["refined_brief"],
        "escalation_request" => &["question", "reason"],
        "synthesis_submit" | "answer_submit" => &["text"],
        "result_submit" => &["summary", "report_title", "report", "blocker"],
        "write_report" => &["summary", "title"],
        _ => &[],
    };
    fields
        .iter()
        .find(|field| mismatches(language, &args[**field]))
        .map(|field| (*field).to_owned())
        .or_else(|| match name {
            "synthesis_submit" | "answer_submit" => item_field(
                language,
                args,
                "not_verified",
                &["item", "description", "blocker"],
            ),
            "result_submit" => item_field(language, args, "remaining", &[])
                .or_else(|| item_field(language, args, "not_covered", &["item", "blocker"]))
                .or_else(|| item_field(language, args, "findings", &["fix"]))
                .or_else(|| item_field(language, args, "goal_coverage", &["note"])),
            _ => None,
        })
}

pub(super) fn live_mismatch(
    db: &rusqlite::Connection,
    identity: &cortex_core::channels::Identity,
    channel: &str,
    name: &str,
    args: &Value,
) -> cortex_core::CoreResult<Option<(&'static str, String)>> {
    if !guarded(name) {
        return Ok(None);
    }
    if let Some(key) = args["request_key"].as_str() {
        let existing: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM runtime_requests WHERE task_id=? AND actor=? AND request_key=?)",
            (&identity.task, channel, key), |row| row.get(0),
        )?;
        // Leave a retained request to its own replay and conflict checks.
        if existing {
            return Ok(None);
        }
    }
    let language = authored_language(db, identity)?;
    Ok(mismatch_field(language, name, args).map(|field| (language, field)))
}

pub(super) fn reply(language: &str, field: &str) -> Value {
    let mut reply = crate::native_tool_errors::reply_at("publication_language_mismatch", field);
    let hint = match language {
        "ru" => {
            "Перепишите указанный текст по-русски и повторите ту же операцию. Цитаты, идентификаторы и команды сохраняйте без изменений."
        }
        _ => {
            "Rewrite the indicated prose in English and retry the same operation. Preserve quotations, identifiers and commands."
        }
    };
    reply["structuredContent"]["language"] = serde_json::json!(language);
    reply["structuredContent"]["hint"] = serde_json::json!(hint);
    reply["content"][0]["text"] = serde_json::json!(reply["structuredContent"].to_string());
    reply
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn authored_language_blocks_clear_mismatch_without_converting_evidence() {
        for (language, text) in [
            (
                "ru",
                "Please choose the route and continue with verification.",
            ),
            (
                "ru",
                "Проверка завершена.\n\nThe report is ready and the tests passed.",
            ),
            ("en", "Выберите один из вариантов и подтвердите решение."),
            ("en", "## Готово"),
            ("en", "Update: проверка завершена."),
            ("en", "Нужна помощь."),
            (
                "en",
                "The first result is available. Это важно для проверки.",
            ),
            ("ru", "## Done"),
            ("ru", "Tests passed."),
            ("ru", "Need help"),
        ] {
            assert!(obvious_mismatch(language, text), "{text}");
        }
        for (language, text) in [
            ("ru", "OpenAI Codex"),
            ("ru", "Состояние: `Done`"),
            ("en", "The upstream status is `Готово`."),
            (
                "en",
                "For client «Нужна помощь» we retained the original label.",
            ),
            ("ru", "Проверка Docker и Linux завершена."),
            ("ru", "Результат: `the original English text is preserved`."),
            (
                "ru",
                "Прямая цитата: «Please choose the route and confirm the change.»",
            ),
            (
                "ru",
                "Текст договора:\n> This document is governed by the laws of England.\n\nПеревод готов.",
            ),
            (
                "ru",
                "~~~bash\nprintf 'The tests are available and can run.'\n~~~\nПроверка выполнена.",
            ),
            ("ru", "$ print the literal command exactly as written"),
            ("ru", "cargo test --locked"),
            (
                "en",
                "The `русский_вариант` key names the localized artifact.",
            ),
        ] {
            assert!(!obvious_mismatch(language, text), "{text}");
        }
    }

    #[test]
    fn nested_question_option_refusal_names_the_exact_field() {
        let args = json!({"questions":[{"question":"Какую сборку проверить?", "options":[
            {"label":"OpenAI Codex", "detail":"Текущий вариант по умолчанию."},
            {"label":"Claude Code", "detail":"Please review the report and then choose this option."}
        ]}]});
        let field = mismatch_field("ru", "ask_question", &args).unwrap();
        assert_eq!(field, "questions[0].options[1].detail");
        let response = reply("ru", &field);
        assert_eq!(response["isError"], true);
        assert_eq!(
            response["structuredContent"]["code"],
            "publication_language_mismatch"
        );
        assert_eq!(response["structuredContent"]["field"], field);
        assert_eq!(response["structuredContent"]["language"], "ru");
        assert!(!response.to_string().contains("then choose"));
    }
    #[test]
    fn live_role_and_draft_guard_precede_publication_and_preserve_replay() {
        use cortex_core::{
            CoreError, OpenMode, ProjectKey, Store, StoreChannel,
            channels::Identity,
            lifecycle::TaskMachine,
            store::documents::{Publication, Publisher},
        };
        let root =
            std::env::temp_dir().join(format!("language-guard-{}", crate::identity().unwrap()));
        std::fs::create_dir(&root).unwrap();
        let store = Store::open(
            ProjectKey::new(&root, StoreChannel::Dev).unwrap(),
            OpenMode::Initialize,
        )
        .unwrap();
        TaskMachine::new(&store)
            .create("t", "English fixture", "owner")
            .unwrap();
        store
            .write(|db| {
                cortex_core::lifecycle::event_tx(
                    db,
                    "t",
                    "NATIVE_TASK_SETTINGS",
                    json!({"settings":{"language":"ru"}}),
                )?;
                Ok(())
            })
            .unwrap();
        let mut who = Identity {
            task: "t".into(),
            attempt: "a".into(),
            principal: "owner".into(),
            epoch: 1,
            role: "coordinator".into(),
            profile: None,
            stage: None,
            read_only: false,
            assignment: None,
            session: None,
        };
        let question = json!({"question":"Как действуем?", "options":["OpenAI Codex", "Please choose the other route."],"request_key":"q"});
        let result = store
            .read(|db| live_mismatch(db, &who, "channel", "user_question_request", &question))
            .unwrap();
        assert_eq!(result, Some(("ru", "options[1]".into())));
        who.role = "worker".into();
        let publisher = Publisher::new(&store);
        let draft = publisher
            .create_draft("t", "owner", "general", "draft")
            .unwrap();
        let first_line = draft.markdown.lines().next().unwrap();
        let body = format!("{first_line}\n\n## Проверка завершена\n");
        publisher
            .write_draft("t", "owner", &draft.draft_id, &body)
            .unwrap();
        let meta = || Publication {
            title: "Verification",
            summary: "The test was run.",
            author: "Worker",
            source_revision: 0,
            artifacts: json!([]),
        };
        let language = store.read(|db| authored_language(db, &who)).unwrap();
        assert_eq!(language, "en");
        let check = |markdown: &str| {
            if obvious_mismatch(language, markdown) {
                return Err(CoreError::Refused("publication_language_mismatch"));
            }
            Ok(())
        };
        assert_eq!(
            publisher
                .publish_checked("t", "owner", &draft.draft_id, "result", meta(), check)
                .unwrap_err()
                .code(),
            "publication_language_mismatch"
        );
        let count: i64 = store
            .read(|db| {
                Ok(
                    db.query_row("SELECT count(*) FROM reports WHERE task_id='t'", [], |r| {
                        r.get(0)
                    })?,
                )
            })
            .unwrap();
        assert_eq!(count, 0);
        let corrected = format!("{first_line}\n\nThe test was run.\n\n> Проверка завершена.\n");
        publisher
            .write_draft("t", "owner", &draft.draft_id, &corrected)
            .unwrap();
        let published = publisher
            .publish_checked("t", "owner", &draft.draft_id, "result", meta(), check)
            .unwrap();
        let replay = publisher
            .publish_checked("t", "owner", &draft.draft_id, "result", meta(), |_| {
                panic!("settled replay reconsidered")
            })
            .unwrap();
        assert_eq!(replay.report_id, published.report_id);
        drop(store);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
