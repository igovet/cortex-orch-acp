//! Display labels only: never use a label as a routing role or for authorization.
use std::borrow::Cow;

// Most specific delivery disciplines first; the first two recognized modules win.
const LABELS: &[(&str, &str, &str)] = &[
    ("backend", "Backend", "Backend developer"),
    ("frontend", "Frontend", "Frontend developer"),
    ("mobile", "Mobile", "Mobile developer"),
    ("architecture", "Architecture", "Architect"),
    ("security", "Security", "Security engineer"),
    ("database", "Database", "Database engineer"),
    ("data", "Data", "Data engineer"),
    ("operations", "DevOps", "DevOps engineer"),
    ("performance", "Performance", "Performance engineer"),
    ("accessibility", "Accessibility", "Accessibility specialist"),
    ("ux", "UX", "UX designer"),
    ("testing", "QA", "QA engineer"),
    ("documentation", "Documentation", "Technical writer"),
    ("debugging", "Debugging", "Debugging specialist"),
    ("refactoring", "Refactoring", "Refactoring specialist"),
    ("planning", "Planning", "Planner"),
];

pub fn is_adaptive(role: &str) -> bool {
    matches!(
        role.strip_prefix("worker-").unwrap_or(role),
        "general" | "explorer"
    )
}

/// Returns a human label for an adaptive role; other role spellings are preserved.
pub fn display_label<'a>(
    role: &'a str,
    competencies: impl IntoIterator<Item = &'a str>,
) -> Cow<'a, str> {
    if !is_adaptive(role) {
        return Cow::Borrowed(role);
    }
    let explorer = matches!(role, "explorer" | "worker-explorer");
    let modules = competencies.into_iter().collect::<Vec<_>>();
    let mut selected = LABELS.iter().filter(|(id, _, _)| modules.contains(id));
    match (selected.next(), selected.next(), explorer) {
        (None, _, false) => "Developer".into(),
        (None, _, true) => "Investigator".into(),
        (Some((_, _, label)), None, false) => (*label).into(),
        (Some((_, short, _)), None, true) => format!("{short} investigator").into(),
        (Some(("frontend", _, _)), Some(("ux", _, _)), false) => "Frontend / UX developer".into(),
        (Some((_, a, _)), Some((_, b, _)), _) => {
            let noun = if explorer {
                "investigator"
            } else {
                "developer"
            };
            format!("{a} + {b} {noun}").into()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_labels_cover_every_module_for_both_roles() {
        assert_eq!(
            display_label("worker-general", ["backend"]),
            "Backend developer"
        );
        assert_eq!(
            display_label("explorer", ["backend"]),
            "Backend investigator"
        );
        assert_eq!(
            display_label("worker-general", ["frontend"]),
            "Frontend developer"
        );
        assert_eq!(
            display_label("explorer", ["frontend"]),
            "Frontend investigator"
        );
        assert_eq!(
            display_label("worker-general", ["mobile"]),
            "Mobile developer"
        );
        assert_eq!(display_label("explorer", ["mobile"]), "Mobile investigator");
        assert_eq!(
            display_label("worker-general", ["architecture"]),
            "Architect"
        );
        assert_eq!(
            display_label("explorer", ["architecture"]),
            "Architecture investigator"
        );
        assert_eq!(
            display_label("worker-general", ["security"]),
            "Security engineer"
        );
        assert_eq!(
            display_label("explorer", ["security"]),
            "Security investigator"
        );
        assert_eq!(
            display_label("worker-general", ["database"]),
            "Database engineer"
        );
        assert_eq!(
            display_label("explorer", ["database"]),
            "Database investigator"
        );
        assert_eq!(display_label("worker-general", ["data"]), "Data engineer");
        assert_eq!(display_label("explorer", ["data"]), "Data investigator");
        assert_eq!(
            display_label("worker-general", ["operations"]),
            "DevOps engineer"
        );
        assert_eq!(
            display_label("explorer", ["operations"]),
            "DevOps investigator"
        );
        assert_eq!(
            display_label("worker-general", ["performance"]),
            "Performance engineer"
        );
        assert_eq!(
            display_label("explorer", ["performance"]),
            "Performance investigator"
        );
        assert_eq!(
            display_label("worker-general", ["accessibility"]),
            "Accessibility specialist"
        );
        assert_eq!(
            display_label("explorer", ["accessibility"]),
            "Accessibility investigator"
        );
        assert_eq!(display_label("worker-general", ["ux"]), "UX designer");
        assert_eq!(display_label("explorer", ["ux"]), "UX investigator");
        assert_eq!(display_label("worker-general", ["testing"]), "QA engineer");
        assert_eq!(display_label("explorer", ["testing"]), "QA investigator");
        assert_eq!(
            display_label("worker-general", ["documentation"]),
            "Technical writer"
        );
        assert_eq!(
            display_label("explorer", ["documentation"]),
            "Documentation investigator"
        );
        assert_eq!(
            display_label("worker-general", ["debugging"]),
            "Debugging specialist"
        );
        assert_eq!(
            display_label("explorer", ["debugging"]),
            "Debugging investigator"
        );
        assert_eq!(
            display_label("worker-general", ["refactoring"]),
            "Refactoring specialist"
        );
        assert_eq!(
            display_label("explorer", ["refactoring"]),
            "Refactoring investigator"
        );
        assert_eq!(display_label("worker-general", ["planning"]), "Planner");
        assert_eq!(
            display_label("explorer", ["planning"]),
            "Planning investigator"
        );
    }

    #[test]
    fn worker_labels_are_bounded_order_independent_and_display_only() {
        assert_eq!(display_label("worker-general", []), "Developer");
        assert_eq!(
            display_label("worker-explorer", ["unknown"]),
            "Investigator"
        );
        assert_eq!(
            display_label("general", ["ux", "frontend"]),
            "Frontend / UX developer"
        );
        assert_eq!(
            display_label("general", ["database", "testing", "backend", "backend"]),
            "Backend + Database developer"
        );
        for role in [
            "code-reviewer",
            "worker-code-reviewer",
            "verifier",
            "consultant",
            "orchestrator",
            "backend-dev",
        ] {
            assert_eq!(display_label(role, ["ux"]), role);
        }
    }
}
