//! 将账号导出格式转换为统一 auth.json；不读取磁盘、不请求网络或输出凭据。

use super::*;

const MAX_IMPORT_BYTES: usize = 10 * 1024 * 1024;

pub(crate) struct AuthImportEntry {
    pub(crate) auth_json: String,
    pub(crate) alias: Option<String>,
}

/// 先校验所有文档，再按账号身份去重，同一身份保留最后一份凭据
pub(crate) fn parse_auth_import(
    documents: &[String],
    alias: Option<String>,
) -> Result<Vec<AuthImportEntry>, String> {
    if documents.is_empty() {
        return Err("请提供账号 JSON".into());
    }
    if documents.iter().map(String::len).sum::<usize>() > MAX_IMPORT_BYTES {
        return Err("账号 JSON 合计不能超过 10 MB".into());
    }
    let mut normalized = Vec::new();
    let mut positions = std::collections::HashMap::new();
    for (file_index, text) in documents.iter().enumerate() {
        let source = if documents.len() > 1 {
            format!("第 {} 个文件，", file_index + 1)
        } else {
            String::new()
        };
        let entries = parse_document(text).map_err(|error| format!("{source}{error}"))?;
        let single = documents.len() == 1 && entries.len() == 1;
        for (index, entry) in entries.into_iter().enumerate() {
            let (identity, mut entry) = normalize_entry(entry)
                .map_err(|error| format!("{source}第 {} 个账号：{error}", index + 1))?;
            if single && alias.as_ref().is_some_and(|value| !value.trim().is_empty()) {
                entry.alias = alias.clone();
            }
            if let Some(&position) = positions.get(&identity) {
                normalized[position] = entry;
            } else {
                positions.insert(identity, normalized.len());
                normalized.push(entry);
            }
        }
    }
    Ok(normalized)
}

/// 拆分单份 auth.json、扁平凭据、账号数组或 sub2api v1 导出
fn parse_document(text: &str) -> Result<Vec<Value>, String> {
    let root: Value =
        serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|error| {
            // serde 的原始错误可能包含输入片段；只返回位置，避免凭据进入错误提示和日志。
            format!(
                "JSON 格式错误（第 {} 行，第 {} 列）",
                error.line(),
                error.column()
            )
        })?;
    let entries = match root {
        Value::Array(entries) => entries,
        Value::Object(mut object)
            if object.get("type").and_then(Value::as_str) == Some("sub2api-data") =>
        {
            if object.get("version").and_then(Value::as_u64) != Some(1) {
                return Err("仅支持 sub2api-data version 1".into());
            }
            let Some(Value::Array(accounts)) = object.remove("accounts") else {
                return Err("sub2api 导出缺少 accounts 数组".into());
            };
            accounts
        }
        Value::Object(_) => vec![root],
        _ => return Err("请提供账号对象、账号数组或 sub2api 导出 JSON".into()),
    };
    if entries.is_empty() {
        return Err("JSON 中没有可导入的账号".into());
    }
    Ok(entries)
}

fn normalize_entry(entry: Value) -> Result<(String, AuthImportEntry), String> {
    if !entry.is_object() {
        return Err("账号必须是 JSON 对象".into());
    }
    if entry
        .get("auth_mode")
        .is_some_and(|value| value.as_str() != Some("chatgpt"))
    {
        return Err("仅支持 ChatGPT OAuth 登录凭据".into());
    }
    if entry
        .get("platform")
        .is_some_and(|value| value.as_str() != Some("openai"))
    {
        return Err("仅支持 OpenAI OAuth 账号".into());
    }
    if entry.get("credentials").is_some()
        && entry
            .get("type")
            .is_some_and(|value| value.as_str() != Some("oauth"))
    {
        return Err("credentials 仅支持 OAuth 类型".into());
    }
    let credentials = entry
        .get("tokens")
        .or_else(|| entry.get("credentials"))
        .unwrap_or(&entry);
    if !credentials.is_object() {
        return Err("登录凭据必须是 JSON 对象".into());
    }
    let access = credentials
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or("缺少 access_token")?;
    let access_claims = decode_jwt_claims(access).ok_or("access_token 不是有效的 JWT")?;
    let explicit_id = credentials
        .get("account_id")
        .or_else(|| credentials.get("chatgpt_account_id"))
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty());
    let access_id = extract_account_id_from_claims(&access_claims);
    if explicit_id
        .zip(access_id.as_deref())
        .is_some_and(|(left, right)| left != right)
    {
        return Err("account_id 与 access_token 身份不一致".into());
    }
    let identity = explicit_id
        .or(access_id.as_deref())
        .ok_or("缺少账号 account_id")?
        .to_string();
    let mut tokens = serde_json::Map::new();
    tokens.insert("access_token".into(), Value::String(access.into()));
    tokens.insert("account_id".into(), Value::String(identity.clone()));
    for field in ["id_token", "refresh_token"] {
        if let Some(value) = credentials.get(field).filter(|value| !value.is_null()) {
            let value = value
                .as_str()
                .filter(|value| !value.trim().is_empty())
                .ok_or_else(|| format!("{field} 必须是非空字符串"))?;
            if field == "id_token" {
                let claims = decode_jwt_claims(value).ok_or("id_token 不是有效的 JWT")?;
                if extract_account_id_from_claims(&claims).is_some_and(|id| id != identity) {
                    return Err("id_token 与账号身份不一致".into());
                }
            }
            tokens.insert(field.into(), Value::String(value.into()));
        }
    }
    let mut auth = if entry.get("tokens").is_some() {
        entry.clone()
    } else {
        serde_json::json!({})
    };
    auth["OPENAI_API_KEY"] = Value::Null;
    auth["auth_mode"] = Value::String("chatgpt".into());
    auth["tokens"] = Value::Object(tokens);
    if let Some(refresh) = entry
        .get("last_refresh")
        .or_else(|| credentials.get("last_refresh"))
        .and_then(Value::as_str)
    {
        auth["last_refresh"] = Value::String(refresh.into());
    }
    let alias = entry
        .get("name")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .map(String::from);
    Ok((
        identity,
        AuthImportEntry {
            auth_json: serde_json::to_string_pretty(&auth).map_err(display_err)?,
            alias,
        },
    ))
}
