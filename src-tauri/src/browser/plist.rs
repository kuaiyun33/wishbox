use plist::{Dictionary, Value};

/// 这份 Info.plist 是否同时满足网页协议和 HTML 文档两条登记
pub fn is_browser_plist(value: &Value) -> bool {
    let Some(root) = value.as_dictionary() else {
        return false;
    };
    url_claim_ok(root) && html_claim_ok(root)
}

/// 存在 http 或 https，且该条优先级不是 Alternate、None
///
/// 注：缺省优先级按 Default，算通过
fn url_claim_ok(root: &Dictionary) -> bool {
    let Some(Value::Array(types)) = root.get("CFBundleURLTypes") else {
        return false;
    };
    types.iter().any(|item| {
        let Some(entry) = item.as_dictionary() else {
            return false;
        };
        let has_web = strings_of(entry, "CFBundleURLSchemes")
            .iter()
            .any(|scheme| {
                let folded = scheme.to_ascii_lowercase();
                folded == "http" || folded == "https"
            });
        has_web && !rank_rejected(entry)
    })
}

/// 以 Viewer 或 Editor 登记了 HTML，且该条优先级不是 Alternate、None
fn html_claim_ok(root: &Dictionary) -> bool {
    let Some(Value::Array(documents)) = root.get("CFBundleDocumentTypes") else {
        return false;
    };
    documents.iter().any(|item| {
        let Some(entry) = item.as_dictionary() else {
            return false;
        };
        is_html_document(entry) && role_is_viewer_or_editor(entry) && !rank_rejected(entry)
    })
}

fn strings_of(dict: &Dictionary, key: &str) -> Vec<String> {
    match dict.get(key) {
        Some(Value::String(text)) => vec![text.clone()],
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| item.as_string().map(str::to_string))
            .collect(),
        _ => Vec::new(),
    }
}

fn rank_rejected(dict: &Dictionary) -> bool {
    let Some(rank) = dict.get("LSHandlerRank").and_then(Value::as_string) else {
        return false;
    };
    let folded = rank.to_ascii_lowercase();
    folded == "alternate" || folded == "none"
}

fn is_html_document(dict: &Dictionary) -> bool {
    contains_any(
        &strings_of(dict, "LSItemContentTypes"),
        &["public.html", "public.xhtml"],
    ) || contains_any(
        &strings_of(dict, "CFBundleTypeExtensions"),
        &["html", "htm", "xhtml"],
    ) || contains_any(
        &strings_of(dict, "CFBundleTypeMIMETypes"),
        &["text/html", "application/xhtml+xml"],
    )
}

fn role_is_viewer_or_editor(dict: &Dictionary) -> bool {
    dict.get("CFBundleTypeRole")
        .and_then(Value::as_string)
        .is_some_and(|role| {
            let folded = role.to_ascii_lowercase();
            folded == "viewer" || folded == "editor"
        })
}

fn contains_any(values: &[String], expected: &[&str]) -> bool {
    values
        .iter()
        .any(|value| expected.iter().any(|item| value.eq_ignore_ascii_case(item)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dict(pairs: Vec<(&str, Value)>) -> Dictionary {
        pairs
            .into_iter()
            .map(|(key, value)| (key.to_string(), value))
            .collect()
    }

    fn strings(values: &[&str]) -> Value {
        Value::Array(
            values
                .iter()
                .map(|item| Value::String((*item).to_string()))
                .collect(),
        )
    }

    fn browser_like(
        url_rank: Option<&str>,
        html_role: &str,
        html_rank: Option<&str>,
        html_key: &str,
    ) -> Value {
        let mut url_entry = dict(vec![("CFBundleURLSchemes", strings(&["http", "https"]))]);
        if let Some(rank) = url_rank {
            url_entry.insert("LSHandlerRank".to_string(), Value::String(rank.to_string()));
        }
        let mut html_entry = dict(vec![
            ("CFBundleTypeRole", Value::String(html_role.to_string())),
            (html_key, strings(&["public.html"])),
        ]);
        if html_key == "CFBundleTypeExtensions" {
            html_entry.insert(html_key.to_string(), strings(&["html", "htm"]));
        }
        if let Some(rank) = html_rank {
            html_entry.insert("LSHandlerRank".to_string(), Value::String(rank.to_string()));
        }
        Value::Dictionary(dict(vec![
            (
                "CFBundleURLTypes",
                Value::Array(vec![Value::Dictionary(url_entry)]),
            ),
            (
                "CFBundleDocumentTypes",
                Value::Array(vec![Value::Dictionary(html_entry)]),
            ),
        ]))
    }

    #[test]
    fn missing_rank_with_html_viewer_is_browser() {
        let value = browser_like(None, "Viewer", Some("Default"), "LSItemContentTypes");
        assert!(is_browser_plist(&value));
    }

    #[test]
    fn extension_html_is_browser() {
        let value = browser_like(
            Some("Default"),
            "Viewer",
            Some("Default"),
            "CFBundleTypeExtensions",
        );
        assert!(is_browser_plist(&value));
    }

    #[test]
    fn alternate_url_rank_is_not_browser() {
        let value = browser_like(Some("Alternate"), "Viewer", None, "LSItemContentTypes");
        assert!(!is_browser_plist(&value));
    }

    #[test]
    fn url_without_html_is_not_browser() {
        let mut url_entry = dict(vec![("CFBundleURLSchemes", strings(&["https"]))]);
        url_entry.insert(
            "LSHandlerRank".to_string(),
            Value::String("Default".to_string()),
        );
        let value = Value::Dictionary(dict(vec![(
            "CFBundleURLTypes",
            Value::Array(vec![Value::Dictionary(url_entry)]),
        )]));
        assert!(!is_browser_plist(&value));
    }

    #[test]
    fn html_editor_without_url_is_not_browser() {
        let html_entry = dict(vec![
            ("CFBundleTypeRole", Value::String("Editor".to_string())),
            ("LSItemContentTypes", strings(&["public.html"])),
        ]);
        let value = Value::Dictionary(dict(vec![(
            "CFBundleDocumentTypes",
            Value::Array(vec![Value::Dictionary(html_entry)]),
        )]));
        assert!(!is_browser_plist(&value));
    }

    #[test]
    fn alternate_html_rank_is_not_browser() {
        let value = browser_like(
            Some("Default"),
            "Editor",
            Some("Alternate"),
            "LSItemContentTypes",
        );
        assert!(!is_browser_plist(&value));
    }

    #[test]
    fn none_rank_is_not_browser() {
        let value = browser_like(Some("None"), "Viewer", Some("Owner"), "LSItemContentTypes");
        assert!(!is_browser_plist(&value));
    }
}
