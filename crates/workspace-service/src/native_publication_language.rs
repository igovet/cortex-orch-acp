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

/// The prose of one line outside inline quotations. `open` carries the closing
/// delimiter of a quotation that is still open from an earlier line or streamed
/// segment; an unclosed quotation keeps its remaining text as quoted evidence.
fn unquoted(mut line: &str, open: &mut Option<String>) -> String {
    let mut prose = String::new();
    if let Some(closing) = open.as_deref() {
        let Some(end) = line.find(closing) else {
            return prose;
        };
        line = &line[end + closing.len()..];
        prose.push(' ');
        *open = None;
    }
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
            *open = Some(closing.to_owned());
            return prose;
        };
        prose.push(' ');
        line = &suffix[end + closing.len()..];
    }
    prose.push_str(line);
    prose
}

/// The inline quotation still open after `text`, starting from `open`. A streamed
/// segment is not split while a quotation is open, and a later segment continues it.
pub(crate) fn quotation_after(text: &str, open: Option<String>, line_has_text: bool) -> Option<String> {
    let mut open = open;
    scan("", text, &mut open, line_has_text);
    open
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

fn sentence_mismatch(language: &str, prose: &str) -> bool {
    let (mut en, mut ru, mut en_signals, mut ru_signals) = (0usize, 0usize, 0usize, 0usize);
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
    if (language == "ru" && ru == 0 || language == "en" && en_signals == 0)
        && stock_mismatch(language, &words)
    {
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
    scan(language, text, &mut None, false)
}

/// [`obvious_mismatch`] for one streamed segment: `open` carries an inline quotation
/// open across segment boundaries in and out, so quoted evidence that spans lines or
/// segments is never read as prose. Every line is scanned to settle `open`.
pub(crate) fn mismatch_from(language: &str, text: &str, open: &mut Option<String>, line_has_text: bool) -> bool {
    scan(language, text, open, line_has_text)
}

fn scan(language: &str, text: &str, open: &mut Option<String>, line_has_text: bool) -> bool {
    let mut fence: Option<(u8, usize)> = None;
    let mut mismatch = false;
    for (index, segment) in text.split_inclusive('\n').enumerate() {
        let raw = segment.trim_end_matches(['\r', '\n']);
        let line = raw.trim_start();
        if fence.is_none() && line.trim().is_empty() {
            // A paragraph break ends an unclosed inline quotation.
            if segment.ends_with('\n') && (index != 0 || !line_has_text) {
                *open = None;
            }
            continue;
        }
        if fence.is_none() && open.is_some() {
            let prose = unquoted(line, open);
            mismatch |= sentence_mismatch(language, &prose);
            continue;
        }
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
        let prose = unquoted(line, open);
        mismatch |= sentence_mismatch(language, &prose);
    }
    mismatch
}

pub(super) const REPORT_LANGUAGE: &str = "en";

fn publication_language(
    db: &rusqlite::Connection,
    identity: &cortex_core::channels::Identity,
    name: &str,
) -> cortex_core::CoreResult<&'static str> {
    // Only the coordinator's owner-facing chat follows the task selection.
    if identity.role == "coordinator"
        && matches!(name, "user_question_request" | "synthesis_submit" | "answer_submit")
    {
        return cortex_core::lifecycle::domain::task_language_tx(db, &identity.task);
    }
    Ok(REPORT_LANGUAGE)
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
        "write_report" => &["summary", "title", "author"],
        _ => &[],
    };
    fields
        .iter()
        .find(|field| mismatches(language, &args[**field]))
        .map(|field| (*field).to_owned())
        .or_else(|| match name {
            // The core matches item against a retained check name. It is quoted evidence,
            // including for older callers without a translated display label.
            "synthesis_submit" | "answer_submit" => {
                item_field(language, args, "not_verified", &["description", "blocker"])
            }
            "result_submit" => mismatches(language, &args["blocker"]["detail"])
                .then(|| "blocker.detail".to_owned())
                .or_else(|| item_field(language, args, "remaining", &[]))
                .or_else(|| item_field(language, args, "checks", &["name", "blocker", "probe_withdrawn"]))
                .or_else(|| item_field(language, args, "not_covered", &["item", "blocker", "reason"]))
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
    let language = publication_language(db, identity, name)?;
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
            // A paragraph break ends an unclosed quotation; the prose after it counts.
            (
                "ru",
                "Цитата: «Не закрыта\n\nPlease review the report and choose the route.",
            ),
            (
                "ru",
                "Цитата: «The tests passed.»\nPlease review the report and choose the route.",
            ),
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
            // An inline quotation that spans lines stays quoted evidence.
            (
                "ru",
                "Цитата: «The tests passed and the report\nis ready for you to review.»",
            ),
            (
                "ru",
                "Цитата: “The tests passed and\nthe report is ready for you\nto review and download.” Это всё.",
            ),
            (
                "en",
                "Quote: «Проверка завершена, и отчёт\nготов для вашей проверки.»",
            ),
        ] {
            assert!(!obvious_mismatch(language, text), "{text}");
        }
    }

    #[test]
    fn quotation_state_carries_across_segments() {
        let open = quotation_after("Цитата: «The tests passed and", None, false);
        assert_eq!(open.as_deref(), Some("»"));
        let mut carried = open.clone();
        assert!(!mismatch_from("ru", "the report is ready for you to review.\n", &mut carried, false));
        assert_eq!(carried, open);
        assert!(!mismatch_from("ru", "Then the remaining part.» Готово.", &mut carried, false));
        assert_eq!(carried, None);
        assert!(mismatch_from("ru", "Please review the report and choose the route.", &mut carried, false));
        let ticks = quotation_after("Команда: ``cargo test", None, false);
        assert_eq!(ticks.as_deref(), Some("``"));
        assert_eq!(quotation_after("\n\n", ticks, true), None);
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
    fn coordinator_english_publication_and_russian_chat_use_different_guards() {
        use std::os::unix::fs::DirBuilderExt;

        use cortex_core::{
            OpenMode, ProjectKey, Store, StoreChannel,
            channels::{self, Principal},
            lifecycle::{FoundationGuards, TaskMachine},
            TaskState,
        };

        struct Scratch(std::path::PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let root =
            std::env::temp_dir().join(format!("language-guard-{}", crate::identity().unwrap()));
        std::fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        let scratch = Scratch(root);
        let store = Store::open(
            ProjectKey::new(&scratch.0, StoreChannel::Dev).unwrap(),
            OpenMode::Initialize,
        )
        .unwrap();
        let machine = TaskMachine::new(&store);
        let owner = machine.create("t", "English fixture", "owner").unwrap();
        machine.transition("t", &owner, "planning", TaskState::Planning, None, &FoundationGuards).unwrap();
        let (credential, who) = store
            .write(|db| {
                cortex_core::lifecycle::event_tx(
                    db,
                    "t",
                    "NATIVE_TASK_SETTINGS",
                    json!({"settings":{"language":"ru"}}),
                )?;
                let credential = channels::issue_tx(db, "t", &owner, Principal::Coordinator)?;
                channels::bind_session_tx(db, &credential, "language-session")?;
                let who = channels::authenticate(db, &credential.channel_id, credential.secret(), true)?;
                Ok((credential, who))
            })
            .unwrap();
        let mismatch = |name: &str, args: &Value| {
            store.read(|db| live_mismatch(db, &who, &credential.channel_id, name, args)).unwrap()
        };
        let documents = |name: &str, args: &Value| {
            crate::native_documents::execute(&store, &credential, &who, name, args)
        };
        let question = json!({"question":"Как действуем?", "options":["OpenAI Codex", "Please choose the other route."],"request_key":"q"});
        assert_eq!(mismatch("user_question_request", &question), Some(("ru", "options[1]".into())));
        assert_eq!(mismatch("user_question_request", &json!({"question":"Проверьте отчёт и выберите вариант."})), None);
        for name in ["synthesis_submit", "answer_submit"] {
            assert_eq!(mismatch(name, &json!({"text":"The result is ready."})), Some(("ru", "text".into())));
            assert_eq!(mismatch(name, &json!({"text":"Проверка завершена."})), None);
            let mut answer = json!({"text":"Проверка завершена.", "not_verified":[{
                "item":"The release was tested on the production server.",
                "description":"Проверка выпуска на сервере", "blocker":"Доступ отсутствует."
            }]});
            assert_eq!(mismatch(name, &answer), None);
            answer["not_verified"][0].as_object_mut().unwrap().remove("description");
            assert_eq!(mismatch(name, &answer), None);
            answer["not_verified"][0]["blocker"] = json!("The deployment is unavailable.");
            assert_eq!(mismatch(name, &answer), Some(("ru", "not_verified[0].blocker".into())));
        }
        for (tool, field) in [
            ("escalation_request", "question"),
            ("owner_decision_retry", "refined_brief"),
            ("result_submit", "summary"),
            ("result_submit", "report_title"),
            ("result_submit", "report"),
        ] {
            assert_eq!(mismatch(tool, &json!({(field): "The test was run."})), None);
            assert_eq!(mismatch(tool, &json!({(field): "Проверка завершена."})), Some(("en", field.into())));
        }

        let draft = documents("create_draft", &json!({"template":"general","request_key":"draft"})).unwrap();
        let first_line = draft["required_first_line"].as_str().unwrap();
        let write = |body: &str, key: &str| {
            documents("draft_write", &json!({"draft_id":draft["draft_id"],"request_key":key,
                "content":format!("{first_line}\n\n{body}\n")})).unwrap();
        };
        let mut meta = json!({"title":"Verification","summary":"The test was run.","author":"Coordinator",
            "draft_id":draft["draft_id"],"request_key":"publication"});
        for field in ["title", "summary"] {
            let mut mismatch = meta.clone();
            mismatch[field] = json!("Проверка завершена.");
            let refusal = documents("write_report", &mismatch).unwrap();
            assert_eq!(refusal["structuredContent"]["field"], field);
            assert_eq!(refusal["structuredContent"]["language"], "en");
        }
        write("## Проверка завершена", "write-ru");
        assert_eq!(
            documents("write_report", &meta).unwrap_err().code(),
            "publication_language_mismatch"
        );
        let report_count = || store.read(|db| {
            Ok(db.query_row("SELECT count(*) FROM reports WHERE task_id='t'", [], |r| r.get::<_, i64>(0))?)
        }).unwrap();
        assert_eq!(report_count(), 0);
        write("The test was run.\n\n> Проверка завершена.", "write-en");
        meta["request_key"] = json!("corrected-publication");
        let published = documents("write_report", &meta).unwrap();
        assert!(published["report_id"].is_string(), "{published}");
        assert_eq!(report_count(), 1);
        assert_eq!(documents("write_report", &meta).unwrap()["report_id"], published["report_id"]);
        drop(store);
    }
}
