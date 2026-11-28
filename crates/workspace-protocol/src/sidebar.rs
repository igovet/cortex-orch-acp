//! Display-only sidebar read receipts shared by owner clients.
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const LIMIT: usize = 4_096;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mark {
    pub row: String,
    pub code: String,
}

impl Mark {
    fn valid(&self) -> bool {
        let Some((kind, id)) = self.row.split_once(':') else {
            return false;
        };
        matches!(kind, "t" | "s" | "m")
            && identity(id)
            && self.code.len() == 16
            && self
                .code
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
    }
}

pub fn identity(id: &str) -> bool {
    !id.is_empty() && id.chars().count() <= 128 && !id.chars().any(char::is_control)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Read {
    pub project_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MarkSeen {
    pub project_id: String,
    /// Sent only when first taking in a confirmed board; ignored after initialization.
    pub baseline: Option<Vec<Mark>>,
    pub marks: Vec<Mark>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Snapshot {
    pub initialized: bool,
    pub marks: Vec<Mark>,
}

impl Snapshot {
    pub fn valid(&self) -> bool {
        self.marks.len() <= LIMIT && self.marks.iter().all(Mark::valid)
    }
}

pub enum Request {
    Read(Read),
    Mark(MarkSeen),
}
impl Request {
    pub fn project(&self) -> &str {
        match self {
            Self::Read(p) => &p.project_id,
            Self::Mark(p) => &p.project_id,
        }
    }
}
pub fn parse(method: &str, params: Value) -> Result<Request, &'static str> {
    const INVALID: &str = "invalid_sidebar_request";
    let parsed = match method {
        "sidebar.read" => Request::Read(serde_json::from_value(params).map_err(|_| INVALID)?),
        "sidebar.markSeen" => {
            let p: MarkSeen = serde_json::from_value(params).map_err(|_| INVALID)?;
            let baseline = p.baseline.as_deref().unwrap_or_default();
            if p.marks.len().saturating_add(baseline.len()) > LIMIT
                || !p.marks.iter().chain(baseline).all(Mark::valid)
            {
                return Err(INVALID);
            }
            Request::Mark(p)
        }
        _ => return Err(INVALID),
    };
    if !identity(parsed.project()) {
        return Err(INVALID);
    }
    Ok(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn sidebar_requests_are_closed_and_bounded() {
        assert!(parse("sidebar.read", json!({"projectId":"p"})).is_ok());
        assert!(parse("sidebar.read", json!({"projectId":"p","path":"/tmp"})).is_err());
        assert!(parse("sidebar.markSeen", json!({"projectId":"p","marks":[]})).is_ok());
        for row in ["t:", "x:task", "t:task\n"] {
            let params = json!({"projectId":"p","marks":[{"row":row,"code":"0123456789abcdef"}]});
            assert!(parse("sidebar.markSeen", params).is_err());
        }
        for code in ["question text", "0123456789ABCDEF", ""] {
            let params = json!({"projectId":"p","marks":[{"row":"t:task","code":code}]});
            assert!(parse("sidebar.markSeen", params).is_err());
        }
        let mark = json!({"row":"t:task","code":"0123456789abcdef"});
        let params = json!({"projectId":"p","marks":[mark],"baseline":vec![mark; LIMIT]});
        assert!(parse("sidebar.markSeen", params).is_err());
    }
}
