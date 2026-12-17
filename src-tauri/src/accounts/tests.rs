use super::*;
#[cfg(test)]
mod upstream {
    use super::*;
    use crate::accounts::profiles::{
        clear_stale_auth_failure, repair_successfully_reauthorized_profile,
    };
    use tempfile::tempdir;

    #[test]
    fn malformed_nonce_returns_error_instead_of_terminating_application() {
        for length in [0, 1, 11, 13, 32] {
            let envelope = SecretEnvelope {
                v: 1,
                alg: "AES-256-GCM".into(),
                nonce: STANDARD.encode(vec![0u8; length]),
                ciphertext: STANDARD.encode([0u8; 16]),
            };
            assert!(decrypt_secret(&envelope, &[7u8; 32]).is_err());
        }
    }

    #[test]
    fn app_logs_redact_bearer_credentials_and_single_line_messages() {
        assert_eq!(
            redact_log_message("mesh request Authorization: Bearer sensitive-token\nnext line"),
            "mesh request [redacted]"
        );
        assert_eq!(
            redact_log_message("request completed\nwith detail"),
            "request completed with detail"
        );
    }

    #[test]
    fn concurrent_app_log_appends_keep_each_jsonl_record_intact() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("concurrent.jsonl");
        let mut workers = Vec::new();
        for worker in 0..12 {
            let path = path.clone();
            workers.push(std::thread::spawn(move || {
                for sequence in 0..40 {
                    let line = serde_json::json!({
                        "worker": worker,
                        "sequence": sequence,
                        "message": format!("log-{worker}-{sequence}")
                    });
                    append_json_log_line(&path, &line).unwrap();
                }
            }));
        }
        for worker in workers {
            worker.join().unwrap();
        }

        let text = fs::read_to_string(path).unwrap();
        let records = text
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(records.len(), 12 * 40);
        let mut unique = std::collections::HashSet::new();
        for record in records {
            unique.insert((
                record["worker"].as_u64().unwrap(),
                record["sequence"].as_u64().unwrap(),
            ));
        }
        assert_eq!(unique.len(), 12 * 40);
    }

    fn fake_jwt(claims: Value) -> String {
        let header = URL_SAFE_NO_PAD.encode(r#"{"alg":"none","typ":"JWT"}"#);
        let payload = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&claims).unwrap());
        format!("{}.{}.sig", header, payload)
    }

    fn fake_auth(account_id: &str, email: &str) -> String {
        let id_token = fake_jwt(serde_json::json!({
            "email": email,
            "chatgpt_plan_type": "plus",
            "https://api.openai.com/auth": {
                "chatgpt_subscription_active_start": "2026-06-07T11:57:51+00:00",
                "chatgpt_subscription_active_until": "2026-07-07T11:57:51+00:00",
                "chatgpt_subscription_last_checked": "2026-06-28T14:28:03.424632+00:00"
            },
            "chatgpt_user_id": "user-123",
            "organization_id": "org-123",
            "exp": 4102444800_i64
        }));
        let access_token = fake_jwt(serde_json::json!({
            "client_id": "app_test",
            "sub": "user-123",
            "exp": 4102441200_i64
        }));
        serde_json::json!({
            "auth_mode": "chatgpt",
            "OPENAI_API_KEY": null,
            "tokens": {
                "id_token": id_token,
                "access_token": access_token,
                "refresh_token": "rt_test",
                "account_id": account_id
            },
            "last_refresh": "2026-05-06T00:00:00Z"
        })
        .to_string()
    }

    fn test_profile(id: &str, account_id: &str, email: &str) -> AccountProfile {
        let key = [7u8; 32];
        let auth = fake_auth(account_id, email);
        AccountProfile {
            id: id.to_string(),
            alias: email.to_string(),
            note: String::new(),
            enabled: true,
            priority: 100,
            cooldown_until: None,
            quota_rule: QuotaRule::default(),
            summary: summarize_auth(&auth).unwrap(),
            encrypted_auth_json: encrypt_secret(auth.as_bytes(), &key).unwrap(),
            api_config: None,
            usage: UsageStats::default(),
            route_health: RouteHealth::default(),
            source_device_name: None,
            source_device_ip: None,
            created_at: now_string(),
            updated_at: now_string(),
        }
    }

    fn write_text(path: &Path, value: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, value).unwrap();
    }

    #[test]
    fn detects_encrypted_envelopes_in_existing_store() {
        let dir = tempdir().unwrap();
        let path = dir.path().join(STORE_FILE);
        write_text(
            &path,
            r#"{"profiles":[{"encryptedAuthJson":{"v":1,"alg":"AES-256-GCM","nonce":"n","ciphertext":"c"}}]}"#,
        );
        assert!(store_contains_encrypted_data(&path));
    }

    #[test]
    fn empty_store_does_not_block_first_key_creation() {
        let dir = tempdir().unwrap();
        let path = dir.path().join(STORE_FILE);
        write_text(&path, r#"{"profiles":[],"settings":{}}"#);
        assert!(!store_contains_encrypted_data(&path));
    }

    #[test]
    fn first_run_store_initialization_persists_primary_and_recovery_once() {
        let dir = tempdir().unwrap();
        let path = dir.path().join(STORE_FILE);
        let recovery_path = path.with_file_name(STORE_RECOVERY_FILE);
        let store = AppStore::default();

        initialize_default_store_files(&path, &store).unwrap();

        let primary = fs::read_to_string(&path).unwrap();
        let recovery = fs::read_to_string(&recovery_path).unwrap();
        assert_eq!(primary, recovery);
        let decoded: AppStore = serde_json::from_str(&primary).unwrap();
        assert!(decoded.profiles.is_empty());
        assert!(initialize_default_store_files(&path, &store).is_err());
    }

    #[test]
    fn decodes_only_valid_master_keys() {
        let encoded = STANDARD.encode([7u8; 32]);
        assert_eq!(decode_master_key(&encoded), Some([7u8; 32]));
        assert_eq!(decode_master_key("not-base64"), None);
        assert_eq!(decode_master_key(&STANDARD.encode([1u8; 31])), None);
    }

    #[test]
    fn fresh_install_creates_local_master_key_without_touching_keychain() {
        let dir = tempdir().unwrap();
        let mut keychain_called = false;

        let (key, origin) = load_or_create_master_key_in_dir(dir.path(), || {
            keychain_called = true;
            Some([9u8; 32])
        })
        .unwrap();

        assert!(!keychain_called, "全新安装不得访问系统钥匙串");
        assert_eq!(origin, MasterKeyOrigin::CreatedLocalFile);
        let key_path = dir.path().join(LOCAL_KEY_FILE);
        assert_eq!(fs::read(&key_path).unwrap(), key);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&key_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        // 二次加载直接读取本地文件，同样不触发钥匙串
        let (reloaded, second_origin) = load_or_create_master_key_in_dir(dir.path(), || {
            panic!("本地密钥文件已存在时不得访问系统钥匙串");
        })
        .unwrap();
        assert_eq!(reloaded, key);
        assert_eq!(second_origin, MasterKeyOrigin::LocalFile);
    }

    #[test]
    fn existing_local_key_file_supports_raw_and_base64_without_keychain() {
        let dir = tempdir().unwrap();
        let expected = [0x42u8; 32];
        write_text(
            &dir.path().join(STORE_FILE),
            r#"{"profiles":[{"encryptedAuthJson":{"v":1,"alg":"AES-256-GCM","nonce":"n","ciphertext":"c"}}]}"#,
        );
        write_text(
            &dir.path().join(LOCAL_KEY_FILE),
            &format!("{}\n", STANDARD.encode(expected)),
        );

        let (key, origin) = load_or_create_master_key_in_dir(dir.path(), || {
            panic!("存在有效本地密钥文件时不得访问系统钥匙串");
        })
        .unwrap();
        assert_eq!(key, expected);
        assert_eq!(origin, MasterKeyOrigin::LocalFile);
    }

    #[test]
    fn legacy_encrypted_store_migrates_key_from_keychain_once_then_uses_local_file() {
        let dir = tempdir().unwrap();
        let legacy_key = [0x5Au8; 32];
        write_text(
            &dir.path().join(STORE_FILE),
            r#"{"profiles":[{"encryptedAuthJson":{"v":1,"alg":"AES-256-GCM","nonce":"n","ciphertext":"c"}}]}"#,
        );

        let mut keychain_calls = 0usize;
        let (migrated, first_origin) = load_or_create_master_key_in_dir(dir.path(), || {
            keychain_calls += 1;
            Some(legacy_key)
        })
        .unwrap();
        assert_eq!(keychain_calls, 1);
        assert_eq!(migrated, legacy_key);
        assert_eq!(first_origin, MasterKeyOrigin::MigratedFromLegacyKeychain);
        assert_eq!(fs::read(dir.path().join(LOCAL_KEY_FILE)).unwrap(), legacy_key);

        // 模拟后续重启或重装：直接从 local-profile.key 读取，不再访问系统钥匙串
        let (reloaded, second_origin) = load_or_create_master_key_in_dir(dir.path(), || {
            panic!("迁移落盘后不得再次访问系统钥匙串");
        })
        .unwrap();
        assert_eq!(reloaded, legacy_key);
        assert_eq!(second_origin, MasterKeyOrigin::LocalFile);
    }

    #[test]
    fn legacy_auto_login_sqlite_or_recovery_triggers_migration_and_blocks_overwrite() {
        let dir = tempdir().unwrap();
        let legacy_key = [0x3Cu8; 32];
        let db_path = dir.path().join(auto_login::SECRETS_DB_FILE);
        let secrets_store = auto_login::secrets::LoginSecretsStore::open(&db_path, legacy_key).unwrap();
        secrets_store
            .upsert("demo@example.com----Pass#123----GEZDGNBVGY3TQOJQ", 1_700_000_000_000)
            .unwrap();
        drop(secrets_store);

        assert!(data_dir_contains_encrypted_data(dir.path()));

        // 旧钥匙串不可用时绝不生成新密钥覆盖，保护已有自动登录库
        let err = load_or_create_master_key_in_dir(dir.path(), || None).unwrap_err();
        assert_eq!(err, local_key_unavailable_message());
        assert!(!dir.path().join(LOCAL_KEY_FILE).exists());

        // 旧钥匙串可读时自动迁移落盘，随后能够正常解密自动登录记录
        let (migrated, origin) =
            load_or_create_master_key_in_dir(dir.path(), || Some(legacy_key)).unwrap();
        assert_eq!(migrated, legacy_key);
        assert_eq!(origin, MasterKeyOrigin::MigratedFromLegacyKeychain);
        let reopened = auto_login::secrets::LoginSecretsStore::open(&db_path, migrated).unwrap();
        assert_eq!(
            reopened.get("demo@example.com").unwrap(),
            "demo@example.com----Pass#123----GEZDGNBVGY3TQOJQ"
        );

        // 仅 recovery 文件含加密数据时同样拒绝静默新建密钥
        let recovery_dir = tempdir().unwrap();
        write_text(
            &recovery_dir.path().join(STORE_RECOVERY_FILE),
            r#"{"profiles":[{"encryptedAuthJson":{"v":1,"alg":"AES-256-GCM","nonce":"n","ciphertext":"c"}}]}"#,
        );
        assert!(data_dir_contains_encrypted_data(recovery_dir.path()));
        assert!(load_or_create_master_key_in_dir(recovery_dir.path(), || None).is_err());
        assert!(!recovery_dir.path().join(LOCAL_KEY_FILE).exists());
    }

    fn bundle_payload_with_profile(
        codex_home: &Path,
        include_conversations: bool,
    ) -> BundlePayload {
        let files = collect_bundle_files(codex_home, include_conversations).unwrap();
        let metas = files
            .iter()
            .map(|f| BundleFileMeta {
                path: f.path.clone(),
                sha256: f.sha256.clone(),
                bytes: STANDARD.decode(&f.bytes_base64).unwrap().len() as u64,
            })
            .collect::<Vec<_>>();
        BundlePayload {
            manifest: BundleManifest {
                format: EXPORT_FORMAT.to_string(),
                version: EXPORT_VERSION,
                exported_at: now_string(),
                platform: "test".to_string(),
                profile_count: 1,
                include_conversations,
                files: metas,
            },
            settings: AppSettings {
                codex_home: Some(codex_home.to_string_lossy().to_string()),
                current_profile_id: None,
                auto_switch_enabled: true,
                probe_proxy: ProxySettings::default(),
                auto_token_refresh_enabled: false,
                auto_refresh_interval_secs: 60,
                background_token_refresh_enabled: false,
                background_token_refresh_interval_secs: 3_600,
                token_refresh_threshold_secs: 0,
                auto_probe_enabled: true,
                auto_probe_interval_secs: 60,
                routing: RoutingSettings::default(),
            },
            profiles: vec![ExportProfile {
                id: "profile-1".to_string(),
                alias: "primary".to_string(),
                note: String::new(),
                enabled: true,
                priority: 100,
                cooldown_until: None,
                quota_rule: QuotaRule::default(),
                summary: summarize_auth(&fake_auth("acc-1", "one@example.com")).unwrap(),
                auth_json: fake_auth("acc-1", "one@example.com"),
                api_config: None,
                usage: UsageStats::default(),
                source_device_name: None,
                source_device_ip: None,
                created_at: now_string(),
                updated_at: now_string(),
            }],
            files,
        }
    }

    #[test]
    fn excludes_machine_bound_paths() {
        assert!(is_excluded_path("installation_id"));
        assert!(is_excluded_path(".sandbox/setup_marker.json"));
        assert!(is_excluded_path("cap_sid"));
        assert!(is_excluded_path("memories/.git/index"));
        assert!(!is_excluded_path("config.toml"));
        assert!(!is_excluded_path("rules/default.rules"));
    }

    #[test]
    fn detects_conversation_paths() {
        assert!(is_conversation_path("sessions/abc.jsonl"));
        assert!(is_conversation_path("logs_2.sqlite"));
        assert!(!is_conversation_path("memories/user.json"));
    }

    #[test]
    fn secret_envelope_round_trips() {
        let mut key = [0u8; 32];
        OsRng.fill_bytes(&mut key);
        let encrypted = encrypt_secret(b"hello", &key).unwrap();
        let decrypted = decrypt_secret(&encrypted, &key).unwrap();
        assert_eq!(decrypted, b"hello");
    }

    #[test]
    fn codex_launch_env_keeps_loopback_out_of_proxy() {
        let merged = merge_loopback_no_proxy(Some("example.com,127.0.0.1"));

        assert!(merged.contains("example.com"));
        assert!(merged.contains("127.0.0.1"));
        assert!(merged.contains("localhost"));
        assert!(merged.contains("::1"));
    }

    #[test]
    fn codex_launch_env_uses_saved_proxy_url() {
        assert_eq!(
            codex_launch_proxy_url(Some(&ProxySettings {
                enabled: true,
                url: "127.0.0.1:7890".to_string(),
            }))
            .as_deref(),
            Some("http://127.0.0.1:7890")
        );
        assert!(
            codex_launch_proxy_url(Some(&ProxySettings {
                enabled: false,
                url: "127.0.0.1:7890".to_string(),
            }))
            .is_none()
        );
    }

    #[test]
    fn chromium_proxy_url_uses_chrome_compatible_scheme() {
        assert_eq!(
            chromium_proxy_url(Some(&ProxySettings {
                enabled: true,
                url: "socks5h://127.0.0.1:7898".to_string(),
            }))
            .as_deref(),
            Some("socks5://127.0.0.1:7898")
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_system_proxy_uses_wininet_format() {
        assert_eq!(
            windows_proxy_server_value(Some(&ProxySettings {
                enabled: true,
                url: "socks5h://127.0.0.1:7898".to_string(),
            }))
            .as_deref(),
            Some("socks=127.0.0.1:7898")
        );
    }

    #[test]
    fn codex_env_file_replaces_only_proxy_keys() {
        let rendered = render_codex_proxy_env(
            "OPENAI_API_KEY=keep\nALL_PROXY=socks5://127.0.0.1:1080\nNO_PROXY=example.com\n",
            &ProxySettings {
                enabled: true,
                url: "socks5h://127.0.0.1:7898".to_string(),
            },
        );

        assert!(rendered.contains("OPENAI_API_KEY=keep"));
        assert!(rendered.contains("ALL_PROXY=socks5h://127.0.0.1:7898"));
        assert!(rendered.contains("HTTPS_PROXY=socks5h://127.0.0.1:7898"));
        assert!(rendered.contains("NO_PROXY=example.com,localhost,127.0.0.1,::1,[::1],0.0.0.0"));
        assert!(!rendered.contains("ALL_PROXY=socks5://127.0.0.1:1080"));
    }

    #[test]
    fn rejects_unsafe_relative_paths() {
        assert!(safe_relative_path("../auth.json").is_err());
        assert!(safe_relative_path("rules/default.rules").is_ok());
    }

    #[test]
    fn summarizes_auth_from_jwt_claims() {
        let summary = summarize_auth(&fake_auth("acc-1", "one@example.com")).unwrap();
        assert_eq!(summary.auth_mode.as_deref(), Some("chatgpt"));
        assert_eq!(summary.email.as_deref(), Some("one@example.com"));
        assert_eq!(summary.plan.as_deref(), Some("plus"));
        assert_eq!(
            summary.subscription_active_until.as_deref(),
            Some("2026-07-07T11:57:51+00:00")
        );
        assert_eq!(
            summary.subscription_last_checked.as_deref(),
            Some("2026-06-28T14:28:03.424632+00:00")
        );
        assert_eq!(summary.account_id.as_deref(), Some("acc-1"));
        assert_eq!(summary.user_id.as_deref(), Some("user-123"));
        assert_eq!(summary.organization_id.as_deref(), Some("org-123"));
        assert_eq!(summary.id_token_exp, Some(4102444800));
        assert_eq!(summary.access_token_exp, Some(4102441200));
    }

    #[test]
    fn imports_native_flat_array_and_sub2api_json_without_changing_tokens() {
        let auth: Value =
            serde_json::from_str(&fake_auth("acc-import", "import@example.test")).unwrap();
        let mut flat = auth["tokens"].clone();
        flat["type"] = serde_json::json!("codex");
        flat["last_refresh"] = auth["last_refresh"].clone();
        let exported = serde_json::json!({ "name": "Imported", "platform": "openai", "type": "oauth", "credentials": flat });
        for input in [
            auth.clone(),
            flat.clone(),
            serde_json::json!([flat]),
            exported.clone(),
            serde_json::json!({"type":"sub2api-data", "version":1, "proxies":[], "accounts":[exported]}),
        ] {
            let parsed = auth_import::parse_auth_import(&[input.to_string()], None).unwrap();
            assert_eq!(parsed.len(), 1);
            let normalized: Value = serde_json::from_str(&parsed[0].auth_json).unwrap();
            assert_eq!(normalized["tokens"], auth["tokens"]);
            assert_eq!(normalized["last_refresh"], auth["last_refresh"]);
            assert_eq!(normalized["auth_mode"], "chatgpt");
        }
    }

    #[test]
    fn json_import_deduplicates_identity_and_keeps_last_credentials() {
        let first: Value =
            serde_json::from_str(&fake_auth("acc-import", "import@example.test")).unwrap();
        let mut second = first.clone();
        second["tokens"]["refresh_token"] = serde_json::json!("rt_replaced");
        let parsed =
            auth_import::parse_auth_import(&[serde_json::json!([first, second]).to_string()], None)
                .unwrap();
        assert_eq!(parsed.len(), 1);
        let normalized: Value = serde_json::from_str(&parsed[0].auth_json).unwrap();
        assert_eq!(normalized["tokens"]["refresh_token"], "rt_replaced");
    }

    #[test]
    fn json_import_merges_files_before_deduplication_and_preserves_export_names() {
        let first = fake_auth("first", "first@example.test");
        let second: Value = serde_json::from_str(&fake_auth("second", "second@example.test")).unwrap();
        let mut replacement: Value = serde_json::from_str(&first).unwrap();
        replacement["tokens"]["refresh_token"] = serde_json::json!("updated");
        let documents = [
            first,
            serde_json::json!([second]).to_string(),
            serde_json::json!({
                "type": "sub2api-data", "version": 1,
                "accounts": [{"name": "Updated", "credentials": replacement["tokens"]}]
            }).to_string(),
        ];
        let entries = auth_import::parse_auth_import(&documents, Some("Single only".into())).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].alias.as_deref(), Some("Updated"));
        assert!(entries[1].alias.is_none());
        let updated: Value = serde_json::from_str(&entries[0].auth_json).unwrap();
        assert_eq!(updated["tokens"]["refresh_token"], "updated");
        let other: Value = serde_json::from_str(&entries[1].auth_json).unwrap();
        assert_eq!(other["tokens"]["account_id"], "second");
    }

    #[test]
    fn json_import_rejects_invalid_files_as_a_batch_without_echoing_contents() {
        assert!(auth_import::parse_auth_import(&[], None).is_err());
        let first = fake_auth("first", "first@example.test");
        for invalid in ["{private-value", "[]", r#"{"access_token":"private-value"}"#] {
            let error = auth_import::parse_auth_import(&[first.clone(), invalid.into()], None)
                .err()
                .unwrap();
            assert!(error.starts_with("第 2 个文件"));
            assert!(!error.contains("private-value"));
        }
        let oversized = [first, " ".repeat(10 * 1024 * 1024)];
        let error = auth_import::parse_auth_import(&oversized, None).err().unwrap();
        assert!(error.contains("10 MB"));
    }

    #[test]
    fn json_import_uses_single_alias_and_export_names_for_batches() {
        let auth: Value =
            serde_json::from_str(&fake_auth("acc-import", "import@example.test")).unwrap();
        let exported = serde_json::json!({"platform":"openai", "type":"oauth", "name":"From export", "credentials":auth["tokens"]});
        let single =
            auth_import::parse_auth_import(&[exported.to_string()], Some("Custom alias".into()))
                .unwrap();
        assert_eq!(single[0].alias.as_deref(), Some("Custom alias"));
        let mut other = exported.clone();
        other["credentials"]["account_id"] = serde_json::json!("acc-other");
        other["name"] = serde_json::json!("Other export");
        let batch = auth_import::parse_auth_import(
            &[serde_json::json!([exported, other]).to_string()],
            Some("Do not reuse".into()),
        )
        .unwrap();
        assert_eq!(batch[0].alias.as_deref(), Some("From export"));
        assert_eq!(batch[1].alias.as_deref(), Some("Other export"));
    }

    #[test]
    fn json_import_rejects_invalid_batches_before_updating_any_account() {
        let auth: Value =
            serde_json::from_str(&fake_auth("acc-import", "import@example.test")).unwrap();
        let invalid = serde_json::json!({"platform":"anthropic", "type":"oauth", "credentials":auth["tokens"]});
        let result =
            auth_import::parse_auth_import(&[serde_json::json!([auth, invalid]).to_string()], None);
        assert_eq!(
            result.err().as_deref(),
            Some("第 2 个账号：仅支持 OpenAI OAuth 账号")
        );
    }

    #[test]
    fn json_import_rejects_empty_missing_and_conflicting_credentials() {
        let auth: Value =
            serde_json::from_str(&fake_auth("acc-import", "import@example.test")).unwrap();
        let mut bad_access = auth.clone();
        bad_access["tokens"]["access_token"] = Value::Null;
        let mut bad_id = auth.clone();
        bad_id["tokens"]["id_token"] = serde_json::json!("not-a-jwt");
        let mut conflicting = auth.clone();
        conflicting["tokens"]["access_token"] = serde_json::json!(fake_jwt(
            serde_json::json!({"exp":4102441200_i64,"https://api.openai.com/auth":{"chatgpt_account_id":"different"}})
        ));
        let mut conflicting_id = auth.clone();
        conflicting_id["tokens"]["id_token"] = conflicting["tokens"]["access_token"].clone();
        let mut bad_refresh = auth.clone();
        bad_refresh["tokens"]["refresh_token"] = serde_json::json!({"unexpected":"object"});
        for input in [
            serde_json::json!([]),
            serde_json::json!(null),
            serde_json::json!([123]),
            serde_json::json!({}),
            serde_json::json!({"type":"sub2api-data","version":2,"accounts":[auth]}),
            bad_access,
            bad_id,
            conflicting,
            conflicting_id,
            bad_refresh,
        ] {
            assert!(auth_import::parse_auth_import(&[input.to_string()], None).is_err());
        }
    }

    #[test]
    fn json_import_preserves_native_extensions_and_accepts_utf8_bom() {
        let mut auth: Value =
            serde_json::from_str(&fake_auth("acc-import", "import@example.test")).unwrap();
        auth["custom_metadata"] = serde_json::json!({"organization":"keep"});
        let parsed = auth_import::parse_auth_import(&[format!("\u{feff}{}", auth)], None).unwrap();
        let normalized: Value = serde_json::from_str(&parsed[0].auth_json).unwrap();
        assert_eq!(normalized["custom_metadata"], auth["custom_metadata"]);
    }

    #[test]
    fn json_import_errors_never_echo_credential_content() {
        let error = auth_import::parse_auth_import(
            &["{\"access_token\": extremely-sensitive-unquoted-token}".into()],
            None,
        )
        .err()
        .unwrap();
        assert!(error.starts_with("JSON 格式错误"));
        assert!(!error.contains("sensitive"));
        let oversized = " ".repeat(10 * 1024 * 1024 + 1);
        assert!(auth_import::parse_auth_import(&[oversized], None).is_err());
    }

    #[test]
    fn imported_access_only_account_uses_claimed_identity_and_email() {
        let access = fake_jwt(
            serde_json::json!({"exp":4102441200_i64,"https://api.openai.com/auth":{"chatgpt_account_id":"acc-access", "chatgpt_plan_type":"plus"}, "https://api.openai.com/profile":{"email":"access@example.test"}}),
        );
        let entries = auth_import::parse_auth_import(
            &[serde_json::json!({"access_token":access}).to_string()],
            None,
        )
        .unwrap();
        let summary = summarize_auth(&entries[0].auth_json).unwrap();
        assert_eq!(summary.account_id.as_deref(), Some("acc-access"));
        assert_eq!(summary.email.as_deref(), Some("access@example.test"));
    }

    #[test]
    fn imported_profile_updates_preserve_identity_metadata_and_current_selection() {
        let key = [7u8; 32];
        let mut existing = test_profile("saved", "acc-import", "import@example.test");
        existing.alias = "Keep alias".into();
        existing.note = "Keep note".into();
        existing.priority = 42;
        existing.quota_rule.hourly_limit = Some(25);
        let created = existing.created_at.clone();
        let mut store = AppStore {
            profiles: vec![existing],
            ..Default::default()
        };
        store.settings.current_profile_id = Some("saved".into());
        let auth = fake_auth("acc-import", "import@example.test");
        assert!(
            profiles::upsert_auth_profile_in_store(&mut store, auth.clone(), None, &key).unwrap()
        );
        assert_eq!(store.profiles.len(), 1);
        let profile = &store.profiles[0];
        assert_eq!(profile.id, "saved");
        assert_eq!(profile.alias, "Keep alias");
        assert_eq!(profile.note, "Keep note");
        assert_eq!(profile.priority, 42);
        assert_eq!(profile.quota_rule.hourly_limit, Some(25));
        assert_eq!(profile.created_at, created);
        assert_eq!(store.settings.current_profile_id.as_deref(), Some("saved"));
        assert_eq!(
            decrypt_secret(&profile.encrypted_auth_json, &key).unwrap(),
            auth.as_bytes()
        );
        assert!(
            !profiles::upsert_auth_profile_in_store(
                &mut store,
                fake_auth("acc-new", "new@example.test"),
                None,
                &key
            )
            .unwrap()
        );
        assert_eq!(store.profiles.len(), 2);
    }

    #[test]
    fn extracts_plan_from_namespaced_jwt_claims() {
        let claims = serde_json::json!({
            "https://api.openai.com/auth": {
                "chatgpt_plan_type": "pro"
            }
        });

        assert_eq!(
            extract_plan_type_from_claims(&claims).as_deref(),
            Some("pro")
        );
    }

    #[test]
    fn extracts_account_id_from_access_token_claims() {
        let claims = serde_json::json!({
            "https://api.openai.com/auth": {
                "chatgpt_account_id": "acc-native-oauth"
            }
        });
        assert_eq!(
            extract_account_id_from_claims(&claims).as_deref(),
            Some("acc-native-oauth")
        );
    }

    #[test]
    fn scans_codex_home_without_reading_secrets_into_output() {
        let dir = tempdir().unwrap();
        write_text(
            &dir.path().join("auth.json"),
            &fake_auth("acc-1", "one@example.com"),
        );

        let scan = scan_codex_home_path(dir.path()).unwrap();

        assert!(scan.exists);
        assert!(scan.has_auth);
        assert_eq!(
            scan.current_auth.unwrap().email.as_deref(),
            Some("one@example.com")
        );
        assert!(scan.migratable.contains(&"config.toml".to_string()));
        assert!(scan.excluded.contains(&"installation_id".to_string()));
    }

    #[test]
    fn store_view_omits_encrypted_auth_json() {
        let store = AppStore {
            settings: AppSettings::default(),
            profiles: vec![test_profile("profile-1", "acc-1", "one@example.com")],
            events: vec![],
        };

        let json = serde_json::to_string(&store_view(store)).unwrap();

        assert!(json.contains("one@example.com"));
        assert!(!json.contains("encryptedAuthJson"));
        assert!(!json.contains("rt_test"));
    }

    #[test]
    fn delete_profile_clears_current_selection_without_touching_others() {
        let mut store = AppStore::default();
        store.settings.current_profile_id = Some("profile-1".to_string());
        store.profiles = vec![
            test_profile("profile-1", "acc-1", "one@example.com"),
            test_profile("profile-2", "acc-2", "two@example.com"),
        ];

        let deleted_alias = delete_profile_from_store(&mut store, "profile-1").unwrap();

        assert_eq!(deleted_alias, "one@example.com");
        assert_eq!(store.settings.current_profile_id, None);
        assert_eq!(store.profiles.len(), 1);
        assert_eq!(store.profiles[0].id, "profile-2");
    }

    #[test]
    fn delete_profile_rejects_missing_profile() {
        let mut store = AppStore::default();

        let result = delete_profile_from_store(&mut store, "missing");

        assert!(result.is_err());
    }

    #[test]
    fn export_profile_selection_filters_by_requested_ids() {
        let profiles = vec![
            test_profile("profile-1", "acc-1", "one@example.com"),
            test_profile("profile-2", "acc-2", "two@example.com"),
            test_profile("profile-3", "acc-3", "three@example.com"),
        ];
        let requested = vec!["profile-3".to_string(), "profile-1".to_string()];

        let selected = select_profiles_for_export(&profiles, Some(&requested), false).unwrap();

        assert_eq!(
            selected
                .iter()
                .map(|profile| profile.id.as_str())
                .collect::<Vec<_>>(),
            vec!["profile-1", "profile-3"]
        );
        assert_eq!(
            select_profiles_for_export(&profiles, None, false)
                .unwrap()
                .len(),
            3
        );
        assert!(select_profiles_for_export(&profiles, Some(&Vec::new()), false).is_err());
        assert!(
            select_profiles_for_export(&profiles, Some(&vec!["missing".to_string()]), false)
                .is_err()
        );
    }

    #[test]
    fn codex_process_detection_excludes_switcher_processes() {
        assert!(!looks_like_codex_process(
            r#"CodexSwitcher.exe 123 Console"#,
            ""
        ));
        assert!(!looks_like_codex_process(
            r#"D:\go\src\cmsCloud\tools\codex-account-switcher\target\debug\codex-account-switcher.exe"#,
            ""
        ));
        assert!(!looks_like_codex_process(
            r#"CommandLine=target/debug/codex_account_switcher.exe"#,
            ""
        ));
        assert!(looks_like_codex_process(
            r#"CommandLine=C:\Users\me\AppData\Roaming\npm\codex.cmd"#,
            ""
        ));
        assert!(looks_like_codex_process(
            "9821 /usr/local/bin/codex --model gpt-5.5",
            ""
        ));
        assert!(looks_like_codex_process(
            r#"CommandLine=C:\Users\me\AppData\Roaming\npm\chatgpt.cmd"#,
            ""
        ));
    }

    #[cfg(windows)]
    #[test]
    fn classifies_windows_desktop_root_without_matching_helpers() {
        assert_eq!(
            classify_codex_process(
                "Codex.exe",
                Some(r"C:\Program Files\WindowsApps\OpenAI.Codex_1.0_x64__test\app\Codex.exe"),
                r#""C:\Program Files\WindowsApps\OpenAI.Codex_1.0_x64__test\app\Codex.exe""#,
                ""
            ),
            Some(CodexLaunchKind::Desktop)
        );
        assert_eq!(
            classify_codex_process(
                "Codex.exe",
                Some(r"C:\Program Files\WindowsApps\OpenAI.Codex_1.0_x64__test\app\Codex.exe"),
                r#""C:\Program Files\WindowsApps\OpenAI.Codex_1.0_x64__test\app\Codex.exe" --type=renderer"#,
                ""
            ),
            None
        );
        assert_eq!(
            classify_codex_process(
                "codex.exe",
                Some(r"C:\npm\node_modules\@openai\codex\vendor\x86_64-pc-windows-msvc\codex.exe"),
                r#"codex.exe --version"#,
                ""
            ),
            Some(CodexLaunchKind::Cli)
        );
        assert_eq!(
            classify_codex_process(
                "ChatGPT.exe",
                Some(r"C:\Program Files\WindowsApps\OpenAI.ChatGPT_1.0_x64__test\app\ChatGPT.exe"),
                r#""C:\Program Files\WindowsApps\OpenAI.ChatGPT_1.0_x64__test\app\ChatGPT.exe""#,
                ""
            ),
            Some(CodexLaunchKind::Desktop)
        );
    }

    #[test]
    fn classifies_cli_without_matching_switcher() {
        assert_eq!(
            classify_codex_process(
                "node.exe",
                Some(r"C:\Program Files\nodejs\node.exe"),
                r#"node.exe C:\npm\node_modules\@openai\codex\bin\codex.js"#,
                ""
            ),
            Some(CodexLaunchKind::Cli)
        );
        assert_eq!(
            classify_codex_process(
                "codex-account-switcher.exe",
                Some(r"G:\CodexSwitcher\codex-account-switcher.exe"),
                r#""G:\CodexSwitcher\codex-account-switcher.exe""#,
                ""
            ),
            None
        );
        assert_eq!(
            classify_codex_process(
                "node.exe",
                Some(r"C:\Program Files\nodejs\node.exe"),
                r#"node.exe C:\npm\node_modules\@openai\chatgpt\bin\chatgpt.js"#,
                ""
            ),
            Some(CodexLaunchKind::Cli)
        );
    }

    #[cfg(windows)]
    #[test]
    fn parses_windows_process_snapshot_using_only_desktop_root() {
        let snapshot = parse_windows_codex_process_json(
            r#"[
                {
                    "ProcessId": 101,
                    "Name": "Codex.exe",
                    "ExecutablePath": "C:\\Program Files\\WindowsApps\\OpenAI.Codex_1.0_x64__test\\app\\Codex.exe",
                    "CommandLine": "\"C:\\Program Files\\WindowsApps\\OpenAI.Codex_1.0_x64__test\\app\\Codex.exe\""
                },
                {
                    "ProcessId": 102,
                    "Name": "Codex.exe",
                    "ExecutablePath": "C:\\Program Files\\WindowsApps\\OpenAI.Codex_1.0_x64__test\\app\\Codex.exe",
                    "CommandLine": "\"C:\\Program Files\\WindowsApps\\OpenAI.Codex_1.0_x64__test\\app\\Codex.exe\" --type=renderer"
                },
                {
                    "ProcessId": 103,
                    "Name": "codex.exe",
                    "ExecutablePath": "C:\\Program Files\\WindowsApps\\OpenAI.Codex_1.0_x64__test\\app\\resources\\codex.exe",
                    "CommandLine": "\"C:\\Program Files\\WindowsApps\\OpenAI.Codex_1.0_x64__test\\app\\resources\\codex.exe\" app-server"
                }
            ]"#,
            "",
        );

        assert_eq!(snapshot.processes.len(), 1);
        assert_eq!(snapshot.processes[0].pid, 101);
        assert_eq!(snapshot.launch_kind(), Some(CodexLaunchKind::Desktop));
    }

    #[cfg(windows)]
    #[test]
    fn parses_windows_chatgpt_process_snapshot() {
        let snapshot = parse_windows_codex_process_json(
            r#"[{
                "ProcessId": 201,
                "Name": "ChatGPT.exe",
                "ExecutablePath": "C:\\Program Files\\WindowsApps\\OpenAI.ChatGPT_1.0_x64__test\\app\\ChatGPT.exe",
                "CommandLine": "\"C:\\Program Files\\WindowsApps\\OpenAI.ChatGPT_1.0_x64__test\\app\\ChatGPT.exe\""
            }]"#,
            "",
        );

        assert_eq!(snapshot.processes.len(), 1);
        assert_eq!(snapshot.processes[0].pid, 201);
        assert_eq!(snapshot.launch_kind(), Some(CodexLaunchKind::Desktop));
    }

    #[test]
    fn codex_process_id_parsing_excludes_switcher_processes() {
        let output = r#"
CommandLine=C:\Users\me\AppData\Roaming\npm\codex.cmd --model gpt-5
ExecutablePath=C:\Users\me\AppData\Roaming\npm\codex.cmd
Name=node.exe
ProcessId=1234

CommandLine=G:\codex_learn\codex-account-switcher\target\debug\codex-account-switcher.exe
ExecutablePath=G:\codex_learn\codex-account-switcher\target\debug\codex-account-switcher.exe
Name=codex-account-switcher.exe
ProcessId=5678

"#;

        assert_eq!(codex_process_ids_from_wmic_output(output, ""), vec![1234]);
    }

    #[test]
    fn compatible_home_uses_chatgpt_when_saved_codex_home_has_no_config() {
        let dir = tempdir().unwrap();
        let codex = dir.path().join(".codex");
        let chatgpt = dir.path().join(".chatgpt");
        fs::create_dir_all(&codex).unwrap();
        fs::create_dir_all(&chatgpt).unwrap();
        write_text(&chatgpt.join("auth.json"), "{}");

        assert_eq!(compatible_official_home(codex), chatgpt);
    }

    #[test]
    fn compatible_home_prefers_newer_official_home() {
        let dir = tempdir().unwrap();
        let codex = dir.path().join(".codex");
        let chatgpt = dir.path().join(".chatgpt");
        fs::create_dir_all(&codex).unwrap();
        fs::create_dir_all(&chatgpt).unwrap();
        write_text(&codex.join("auth.json"), "{}");
        std::thread::sleep(std::time::Duration::from_millis(20));
        write_text(&chatgpt.join("auth.json"), "{}");

        assert_eq!(compatible_official_home(codex), chatgpt);
    }

    #[test]
    fn verify_auth_json_written_detects_mismatch() {
        let dir = tempdir().unwrap();
        let auth_path = dir.path().join("auth.json");
        write_text(&auth_path, r#"{"account":"one"}"#);

        verify_auth_json_written(&auth_path, r#"{"account":"one"}"#).unwrap();
        assert!(verify_auth_json_written(&auth_path, r#"{"account":"two"}"#).is_err());
    }

    #[test]
    fn collect_bundle_files_respects_default_and_conversation_scope() {
        let dir = tempdir().unwrap();
        write_text(&dir.path().join("config.toml"), "model = \"gpt-5.5\"");
        write_text(&dir.path().join("rules/default.rules"), "allow");
        write_text(&dir.path().join("memories/user.json"), "{}");
        write_text(&dir.path().join("sessions/session-1.jsonl"), "{}");
        write_text(&dir.path().join("logs_2.sqlite"), "sqlite");
        write_text(&dir.path().join("installation_id"), "machine-id");
        write_text(&dir.path().join(".sandbox/setup_marker.json"), "{}");

        let default_files = collect_bundle_files(dir.path(), false).unwrap();
        let default_paths = default_files
            .iter()
            .map(|f| f.path.as_str())
            .collect::<Vec<_>>();
        assert!(default_paths.contains(&"config.toml"));
        assert!(default_paths.contains(&"rules/default.rules"));
        assert!(default_paths.contains(&"memories/user.json"));
        assert!(!default_paths.contains(&"sessions/session-1.jsonl"));
        assert!(!default_paths.contains(&"installation_id"));
        assert!(!default_paths.contains(&".sandbox/setup_marker.json"));

        let full_files = collect_bundle_files(dir.path(), true).unwrap();
        let full_paths = full_files
            .iter()
            .map(|f| f.path.as_str())
            .collect::<Vec<_>>();
        assert!(full_paths.contains(&"sessions/session-1.jsonl"));
        assert!(full_paths.contains(&"logs_2.sqlite"));
        assert!(!full_paths.contains(&"installation_id"));
    }

    #[test]
    fn encrypted_export_bundle_round_trips_and_rejects_wrong_password() {
        let dir = tempdir().unwrap();
        let bundle_path = dir.path().join("codex-switcher.zip.enc");
        write_text(&dir.path().join("config.toml"), "model = \"gpt-5.5\"");
        write_text(&dir.path().join("rules/default.rules"), "allow");
        let payload = bundle_payload_with_profile(dir.path(), false);
        let zip_bytes = zip_payload(&payload).unwrap();
        let encrypted = encrypt_export(&zip_bytes, "strong-password").unwrap();
        fs::write(&bundle_path, serde_json::to_vec(&encrypted).unwrap()).unwrap();

        let restored = read_bundle(bundle_path.to_str().unwrap(), "strong-password").unwrap();

        assert_eq!(restored.manifest.profile_count, 1);
        assert_eq!(
            restored.profiles[0].summary.email.as_deref(),
            Some("one@example.com")
        );
        assert!(restored.files.iter().any(|f| f.path == "config.toml"));
        assert!(read_bundle(bundle_path.to_str().unwrap(), "").is_err());
        assert!(read_bundle(bundle_path.to_str().unwrap(), "wrong-password").is_err());
    }

    #[test]
    fn plaintext_export_bundle_round_trips_without_password() {
        let dir = tempdir().unwrap();
        let bundle_path = dir.path().join("codex-switcher.zip");
        write_text(&dir.path().join("config.toml"), "model = \"gpt-5.5\"");
        let payload = bundle_payload_with_profile(dir.path(), false);
        let zip_bytes = zip_payload(&payload).unwrap();
        fs::write(&bundle_path, zip_bytes).unwrap();

        let restored = read_bundle(bundle_path.to_str().unwrap(), "").unwrap();

        assert_eq!(restored.manifest.profile_count, 1);
        assert_eq!(
            restored.profiles[0].summary.email.as_deref(),
            Some("one@example.com")
        );
        assert!(restored.files.iter().any(|f| f.path == "config.toml"));
    }

    #[test]
    fn backup_replace_and_restore_auth_file() {
        let dir = tempdir().unwrap();
        let auth_path = dir.path().join("auth.json");
        write_text(&auth_path, "old-auth");

        let backup = backup_auth_file(&auth_path).unwrap().unwrap();
        replace_file_with_rollback(&auth_path, b"new-auth", Some(&backup)).unwrap();
        assert_eq!(fs::read_to_string(&auth_path).unwrap(), "new-auth");

        let latest = latest_backup(dir.path()).unwrap();
        fs::copy(latest, &auth_path).unwrap();
        assert_eq!(fs::read_to_string(&auth_path).unwrap(), "old-auth");
    }

    #[test]
    fn import_bundle_payload_semantics_are_safe() {
        let dir = tempdir().unwrap();
        write_text(&dir.path().join("config.toml"), "model = \"gpt-5.5\"");
        let mut payload = bundle_payload_with_profile(dir.path(), true);
        payload.files.push(BundleFile {
            path: "sessions/session-1.jsonl".to_string(),
            sha256: hex_sha256(b"conversation"),
            bytes_base64: STANDARD.encode(b"conversation"),
        });
        payload.files.push(BundleFile {
            path: "installation_id".to_string(),
            sha256: hex_sha256(b"bad"),
            bytes_base64: STANDARD.encode(b"bad"),
        });
        let target = tempdir().unwrap();
        let mut restored = 0usize;
        let mut skipped = 0usize;

        for file in payload.files {
            if is_conversation_path(&file.path) {
                skipped += 1;
                continue;
            }
            if is_excluded_path(&file.path) {
                continue;
            }
            let bytes = STANDARD.decode(&file.bytes_base64).unwrap();
            assert_eq!(hex_sha256(&bytes), file.sha256);
            let out = target.path().join(safe_relative_path(&file.path).unwrap());
            if let Some(parent) = out.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::write(out, bytes).unwrap();
            restored += 1;
        }

        assert_eq!(restored, 1);
        assert_eq!(skipped, 1);
        assert!(target.path().join("config.toml").exists());
        assert!(!target.path().join("sessions/session-1.jsonl").exists());
        assert!(!target.path().join("installation_id").exists());
    }

    #[test]
    fn push_event_keeps_latest_100_entries() {
        let mut store = AppStore::default();

        for i in 0..150 {
            push_event(&mut store, "info", &format!("event-{i}"));
        }

        assert_eq!(store.events.len(), 100);
        assert_eq!(store.events[0].message, "event-149");
        assert_eq!(store.events[99].message, "event-50");
    }

    #[test]
    fn writes_api_provider_without_removing_mcp_config() {
        let dir = tempdir().unwrap();
        let config_path = dir.path().join("config.toml");
        write_text(
            &config_path,
            "[mcp_servers.demo]\ncommand = \"demo-server\"\n\n[model_providers.old-provider]\nexperimental_bearer_token = \"old-secret\"\n",
        );
        let api_config = ApiProviderConfig {
            provider_id: "my-provider".to_string(),
            base_url: "https://api.example.com/v1".to_string(),
            model: "gpt-custom".to_string(),
            wire_api: "responses".to_string(),
        };

        write_api_provider_config(
            &config_path,
            &api_config,
            "My API",
            &["old-provider".to_string(), "my-provider".to_string()],
        )
        .unwrap();

        let text = fs::read_to_string(config_path).unwrap();
        let document = text.parse::<toml_edit::DocumentMut>().unwrap();
        assert_eq!(document["model"].as_str(), Some("gpt-custom"));
        assert_eq!(document["model_provider"].as_str(), Some("my-provider"));
        assert_eq!(
            document["model_providers"]["my-provider"]["requires_openai_auth"].as_bool(),
            Some(true)
        );
        assert!(
            document["model_providers"]["my-provider"]
                .as_table()
                .unwrap()
                .get("experimental_bearer_token")
                .is_none()
        );
        assert!(
            document
                .as_table()
                .get("disable_response_storage")
                .is_none()
        );
        assert!(document.as_table().get("web_search").is_none());
        assert!(document.as_table().get("model_reasoning_effort").is_none());
        assert!(
            document
                .as_table()
                .get("model_supports_reasoning_summaries")
                .is_none()
        );
        assert_eq!(
            document["mcp_servers"]["demo"]["command"].as_str(),
            Some("demo-server")
        );
        assert!(
            document["model_providers"]
                .as_table()
                .unwrap()
                .get("old-provider")
                .is_none()
        );
    }

    #[test]
    fn writes_official_longcat_codex_options() {
        let dir = tempdir().unwrap();
        let config_path = dir.path().join("config.toml");
        let api_config = ApiProviderConfig {
            provider_id: "longcat".to_string(),
            base_url: "https://api.longcat.chat/openai/v1".to_string(),
            model: "LongCat-2.0".to_string(),
            wire_api: "responses".to_string(),
        };

        write_api_provider_config(
            &config_path,
            &api_config,
            "LongCat",
            &["longcat".to_string()],
        )
        .unwrap();

        let text = fs::read_to_string(config_path).unwrap();
        let document = text.parse::<toml_edit::DocumentMut>().unwrap();
        assert_eq!(document["disable_response_storage"].as_bool(), Some(true));
        assert_eq!(document["web_search"].as_str(), Some("disabled"));
        assert_eq!(document["model_reasoning_effort"].as_str(), Some("high"));
        assert_eq!(
            document["model_supports_reasoning_summaries"].as_bool(),
            Some(true)
        );
        assert_eq!(
            document["model_providers"]["longcat"]["requires_openai_auth"].as_bool(),
            Some(true)
        );
    }

    #[test]
    fn removes_longcat_options_for_other_api_provider() {
        let dir = tempdir().unwrap();
        let config_path = dir.path().join("config.toml");
        write_text(
            &config_path,
            r#"model_provider = "codex"
model = "LongCat-2.0"
disable_response_storage = true
web_search = "disabled"
model_reasoning_effort = "high"
model_supports_reasoning_summaries = true

[model_providers.codex]
name = "codex"
base_url = "https://api.longcat.chat/openai/v1"
wire_api = "responses"
requires_openai_auth = true
"#,
        );
        let api_config = ApiProviderConfig {
            provider_id: "other-api".to_string(),
            base_url: "https://api.example.com/v1".to_string(),
            model: "gpt-custom".to_string(),
            wire_api: "responses".to_string(),
        };

        write_api_provider_config(
            &config_path,
            &api_config,
            "Other API",
            &["codex".to_string(), "other-api".to_string()],
        )
        .unwrap();

        let text = fs::read_to_string(config_path).unwrap();
        let document = text.parse::<toml_edit::DocumentMut>().unwrap();
        assert_eq!(document["model"].as_str(), Some("gpt-custom"));
        assert_eq!(document["model_provider"].as_str(), Some("other-api"));
        assert!(
            document
                .as_table()
                .get("disable_response_storage")
                .is_none()
        );
        assert!(document.as_table().get("web_search").is_none());
        assert!(document.as_table().get("model_reasoning_effort").is_none());
        assert!(
            document
                .as_table()
                .get("model_supports_reasoning_summaries")
                .is_none()
        );
        assert!(
            document
                .as_table()
                .get("model_providers")
                .and_then(|item| item.as_table())
                .and_then(|providers| providers.get("codex"))
                .is_none()
        );
        assert_eq!(
            document["model_providers"]["other-api"]["requires_openai_auth"].as_bool(),
            Some(true)
        );
    }

    #[test]
    fn keeps_non_official_root_options_for_other_api_provider() {
        let dir = tempdir().unwrap();
        let config_path = dir.path().join("config.toml");
        write_text(
            &config_path,
            r#"web_search = "enabled"
model_reasoning_effort = "medium"
"#,
        );
        let api_config = ApiProviderConfig {
            provider_id: "other-api".to_string(),
            base_url: "https://api.example.com/v1".to_string(),
            model: "gpt-custom".to_string(),
            wire_api: "responses".to_string(),
        };

        write_api_provider_config(
            &config_path,
            &api_config,
            "Other API",
            &["other-api".to_string()],
        )
        .unwrap();

        let text = fs::read_to_string(config_path).unwrap();
        let document = text.parse::<toml_edit::DocumentMut>().unwrap();
        assert_eq!(document["web_search"].as_str(), Some("enabled"));
        assert_eq!(document["model_reasoning_effort"].as_str(), Some("medium"));
    }

    #[test]
    fn non_api_cleanup_preserves_ordinary_configs_with_optional_fields_missing() {
        // 普通官方配置通常没有 model_provider，发布版不得因读取缺失字段而中止。
        for original in [
            "model = \"gpt-example\"\nmodel_reasoning_effort = \"high\"\n",
            "# 只有通用设置\nnotify = []\n",
            "model_provider = \"openai\"\n",
            "model_provider = \"custom\"\n[model_providers]\n",
            "model_provider = \"custom\"\n[model_providers.custom]\nname = \"Custom\"\n",
            "model = 1\nmodel_provider = false\nmodel_providers = []\n",
        ] {
            let dir = tempdir().unwrap();
            let path = dir.path().join("config.toml");
            write_text(&path, original);
            remove_longcat_config_for_non_api_account(&path).unwrap();
            assert_eq!(fs::read_to_string(path).unwrap(), original);
        }
    }

    #[test]
    fn non_api_cleanup_handles_partial_longcat_configs() {
        for original in [
            "model = \"LongCat-2.0\"\n",
            "model = \"LongCat-2.0\"\nmodel_provider = \"custom\"\n",
            "model_provider = \"custom\"\n[model_providers.custom]\nbase_url = \"https://api.longcat.chat/openai/v1\"\n",
            "model_provider = \"custom\"\nmodel_providers = { custom = { base_url = \"https://api.longcat.chat/openai/v1\" } }\n",
        ] {
            let dir = tempdir().unwrap();
            let path = dir.path().join("config.toml");
            write_text(&path, original);
            remove_longcat_config_for_non_api_account(&path).unwrap();
            let updated = fs::read_to_string(path).unwrap();
            let document = updated.parse::<toml_edit::DocumentMut>().unwrap();
            assert!(!document_uses_longcat_api(&document));
        }
    }

    #[test]
    fn removes_longcat_config_for_non_api_account() {
        let dir = tempdir().unwrap();
        let config_path = dir.path().join("config.toml");
        write_text(
            &config_path,
            r#"model_provider = "codex"
model = "LongCat-2.0"
disable_response_storage = true
web_search = "disabled"
model_reasoning_effort = "high"
model_supports_reasoning_summaries = true

[model_providers.codex]
name = "codex"
base_url = "https://api.longcat.chat/openai/v1"
wire_api = "responses"
requires_openai_auth = true

[mcp_servers.demo]
command = "demo-server"
"#,
        );

        remove_longcat_config_for_non_api_account(&config_path).unwrap();

        let text = fs::read_to_string(config_path).unwrap();
        let document = text.parse::<toml_edit::DocumentMut>().unwrap();
        assert!(document.as_table().get("model").is_none());
        assert!(document.as_table().get("model_provider").is_none());
        assert!(
            document
                .as_table()
                .get("disable_response_storage")
                .is_none()
        );
        assert!(document.as_table().get("web_search").is_none());
        assert!(document.as_table().get("model_reasoning_effort").is_none());
        assert!(
            document
                .as_table()
                .get("model_supports_reasoning_summaries")
                .is_none()
        );
        assert!(
            document
                .as_table()
                .get("model_providers")
                .and_then(|item| item.as_table())
                .and_then(|providers| providers.get("codex"))
                .is_none()
        );
        assert_eq!(
            document["mcp_servers"]["demo"]["command"].as_str(),
            Some("demo-server")
        );
    }

    #[test]
    fn validates_api_provider_identifiers_and_urls() {
        assert_eq!(normalize_provider_id(" My-API ").unwrap(), "my-api");
        assert!(normalize_provider_id("bad provider").is_err());
        assert_eq!(
            normalize_api_base_url("https://api.example.com/v1/").unwrap(),
            "https://api.example.com/v1"
        );
        assert_eq!(normalize_api_base_url("").unwrap(), DEFAULT_API_BASE_URL);
        assert_eq!(normalize_api_base_url("   ").unwrap(), DEFAULT_API_BASE_URL);
        assert!(normalize_api_base_url("ftp://api.example.com").is_err());
    }

    #[test]
    fn formats_codex_config_files_and_rejects_unknown_targets() {
        let auth =
            format_codex_config_content("auth.json", "{\"tokens\":{\"access_token\":\"a\"}}")
                .unwrap();
        assert!(auth.contains("\n  \"tokens\""));
        assert!(format_codex_config_content("auth.json", "{bad").is_err());

        let config = format_codex_config_content(
            "config.toml",
            "model = \"gpt-5\"\n[model_providers.openai]\nbase_url = \"https://api.openai.com/v1\"\n",
        )
        .unwrap();
        assert!(config.contains("model = \"gpt-5\""));
        assert!(format_codex_config_content("settings.json", "{}").is_err());
    }

    #[test]
    fn reads_config_file_view_and_creates_timestamped_backup() {
        let dir = tempdir().unwrap();
        let config_path = dir.path().join("config.toml");
        write_text(&config_path, "model = \"gpt-5\"");

        let view = read_config_file_view(&config_path).unwrap();
        assert!(view.exists);
        assert!(view.content.contains("gpt-5"));

        let backup = backup_codex_config_file(&config_path).unwrap().unwrap();
        assert!(backup.exists());
        assert!(
            backup
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("config.toml-")
        );
    }

    #[test]
    fn clamps_auto_refresh_intervals() {
        assert_eq!(clamp_interval(1), 30);
        assert_eq!(clamp_interval(60), 60);
        assert_eq!(clamp_interval(99_999), 86_400);
        assert_eq!(clamp_background_token_refresh_interval(60), 3_600);
        assert_eq!(clamp_background_token_refresh_interval(7_200), 7_200);
        assert_eq!(clamp_background_token_refresh_interval(999_999), 604_800);
        assert_eq!(clamp_token_refresh_threshold(0), 0);
        assert_eq!(clamp_token_refresh_threshold(60), 60);
        assert_eq!(clamp_token_refresh_threshold(86_400), 86_400);
    }

    #[test]
    fn refresh_due_defaults_to_expired_or_unknown_access_token() {
        let now = Utc::now().timestamp();

        assert!(should_refresh_access_token(None, 0));
        assert!(should_refresh_access_token(Some(now - 1), 0));
        assert!(!should_refresh_access_token(Some(now + 3_600), 0));
        assert!(should_refresh_access_token(Some(now + 3_600), 3_600));
    }

    #[test]
    fn token_keepalive_skips_only_current_and_relogin_required_profiles() {
        let current = test_profile("current", "acc-1", "one@example.com");
        let mut relogin = test_profile("relogin", "acc-2", "two@example.com");
        relogin.usage.last_token_refresh_status = Some("relogin_required".to_string());
        let other = test_profile("other", "acc-3", "three@example.com");

        assert!(should_skip_profile_token_keepalive(
            &current,
            Some("current"),
            false
        ));
        assert!(should_skip_profile_token_keepalive(
            &relogin,
            Some("current"),
            false
        ));
        assert!(!should_skip_profile_token_keepalive(
            &other,
            Some("current"),
            false
        ));
        assert!(!should_skip_profile_token_keepalive(
            &current,
            Some("current"),
            true
        ));
    }

    #[test]
    fn reauthorization_clears_stale_refresh_failure_without_losing_usage() {
        let mut usage = UsageStats {
            hourly_used: 3,
            daily_used: 7,
            last_probe_status: Some("200".to_string()),
            last_error: Some("refresh_token_reused".to_string()),
            last_token_refresh_at: Some("2026-07-29T07:13:45Z".to_string()),
            last_token_refresh_status: Some("relogin_required".to_string()),
            last_token_refresh_error: Some("refresh_token_reused".to_string()),
            ..UsageStats::default()
        };

        clear_stale_auth_failure(&mut usage);

        assert_eq!(usage.hourly_used, 3);
        assert_eq!(usage.daily_used, 7);
        assert_eq!(usage.last_probe_status.as_deref(), Some("200"));
        assert!(usage.last_error.is_none());
        assert!(usage.last_token_refresh_at.is_none());
        assert!(usage.last_token_refresh_status.is_none());
        assert!(usage.last_token_refresh_error.is_none());

        usage.last_probe_status = Some("401".to_string());
        usage.last_error = Some("HTTP 401 Unauthorized".to_string());
        clear_stale_auth_failure(&mut usage);
        assert!(!usage_has_credential_failure(&usage));
        assert_eq!(usage.hourly_used, 3);
    }

    #[test]
    fn repairs_profile_reauthorized_before_successful_probe() {
        let mut profile = test_profile("reauthorized", "acc-1", "one@example.com");
        profile.updated_at = "2026-07-29T07:14:45Z".to_string();
        profile.summary.access_token_exp = Some(4_102_444_800);
        profile.usage.last_probe_at = Some("2026-07-29T07:20:01Z".to_string());
        profile.usage.last_probe_status = Some("200".to_string());
        profile.usage.last_token_refresh_at = Some("2026-07-29T07:13:45Z".to_string());
        profile.usage.last_token_refresh_status = Some("relogin_required".to_string());
        profile.usage.last_token_refresh_error = Some("refresh_token_reused".to_string());

        assert!(repair_successfully_reauthorized_profile(&mut profile));
        assert!(profile.usage.last_token_refresh_status.is_none());
        assert!(profile.usage.last_token_refresh_error.is_none());
        assert_eq!(profile.usage.last_probe_status.as_deref(), Some("200"));
    }

    #[test]
    fn syncs_rotated_current_auth_into_matching_profile() {
        let mut key = [0u8; 32];
        OsRng.fill_bytes(&mut key);
        let first_auth = fake_auth("acc-1", "one@example.com");
        let second_auth = fake_auth("acc-2", "two@example.com");
        let mut store = AppStore::default();
        store.profiles = vec![
            AccountProfile {
                id: "profile-1".to_string(),
                alias: "one".to_string(),
                note: String::new(),
                enabled: true,
                priority: 100,
                cooldown_until: None,
                quota_rule: QuotaRule::default(),
                summary: summarize_auth(&first_auth).unwrap(),
                encrypted_auth_json: encrypt_secret(first_auth.as_bytes(), &key).unwrap(),
                api_config: None,
                usage: UsageStats::default(),
                route_health: RouteHealth::default(),
                source_device_name: None,
                source_device_ip: None,
                created_at: now_string(),
                updated_at: now_string(),
            },
            AccountProfile {
                id: "profile-2".to_string(),
                alias: "two".to_string(),
                note: String::new(),
                enabled: true,
                priority: 90,
                cooldown_until: None,
                quota_rule: QuotaRule::default(),
                summary: summarize_auth(&second_auth).unwrap(),
                encrypted_auth_json: encrypt_secret(second_auth.as_bytes(), &key).unwrap(),
                api_config: None,
                usage: UsageStats::default(),
                route_health: RouteHealth::default(),
                source_device_name: None,
                source_device_ip: None,
                created_at: now_string(),
                updated_at: now_string(),
            },
        ];
        let rotated_auth = apply_token_refresh_response(
            &first_auth,
            &serde_json::json!({
                "access_token": fake_jwt(serde_json::json!({
                    "client_id": "app_test",
                    "sub": "user-123",
                    "exp": 4102449999_i64
                })),
                "refresh_token": "rt_rotated"
            }),
        )
        .unwrap();

        let synced = sync_auth_json_into_matching_profile(&mut store, &rotated_auth, &key).unwrap();

        assert_eq!(synced.as_deref(), Some("profile-1"));
        let saved = String::from_utf8(
            decrypt_secret(&store.profiles[0].encrypted_auth_json, &key).unwrap(),
        )
        .unwrap();
        let saved: Value = serde_json::from_str(&saved).unwrap();
        assert_eq!(
            saved
                .pointer("/tokens/refresh_token")
                .and_then(Value::as_str),
            Some("rt_rotated")
        );
        let untouched = String::from_utf8(
            decrypt_secret(&store.profiles[1].encrypted_auth_json, &key).unwrap(),
        )
        .unwrap();
        assert_eq!(untouched, second_auth);
    }

    #[test]
    fn skips_current_auth_when_no_profile_identity_matches() {
        let mut key = [0u8; 32];
        OsRng.fill_bytes(&mut key);
        let stored_auth = fake_auth("acc-1", "one@example.com");
        let mut store = AppStore::default();
        store.profiles.push(AccountProfile {
            id: "profile-1".to_string(),
            alias: "one".to_string(),
            note: String::new(),
            enabled: true,
            priority: 100,
            cooldown_until: None,
            quota_rule: QuotaRule::default(),
            summary: summarize_auth(&stored_auth).unwrap(),
            encrypted_auth_json: encrypt_secret(stored_auth.as_bytes(), &key).unwrap(),
            api_config: None,
            usage: UsageStats::default(),
            route_health: RouteHealth::default(),
            source_device_name: None,
            source_device_ip: None,
            created_at: now_string(),
            updated_at: now_string(),
        });

        let synced = sync_auth_json_into_matching_profile(
            &mut store,
            &fake_auth("acc-other", "other@example.com"),
            &key,
        )
        .unwrap();

        assert_eq!(synced, None);
        let saved = String::from_utf8(
            decrypt_secret(&store.profiles[0].encrypted_auth_json, &key).unwrap(),
        )
        .unwrap();
        assert_eq!(saved, stored_auth);
    }

    #[test]
    fn applies_token_refresh_response_without_losing_existing_refresh_token() {
        let original = fake_auth("acc-1", "one@example.com");
        let new_access = fake_jwt(serde_json::json!({
            "client_id": "app_test",
            "sub": "user-123",
            "exp": 4102449999_i64
        }));
        let updated = apply_token_refresh_response(
            &original,
            &serde_json::json!({
                "access_token": new_access
            }),
        )
        .unwrap();
        let auth: Value = serde_json::from_str(&updated).unwrap();

        assert_eq!(
            auth.pointer("/tokens/access_token").and_then(Value::as_str),
            Some(new_access.as_str())
        );
        assert_eq!(
            auth.pointer("/tokens/refresh_token")
                .and_then(Value::as_str),
            Some("rt_test")
        );
        assert!(auth.get("last_refresh").and_then(Value::as_str).is_some());
        assert_eq!(
            summarize_auth(&updated).unwrap().access_token_exp,
            Some(4102449999)
        );
    }

    #[test]
    fn applies_rotated_refresh_token_when_present() {
        let original = fake_auth("acc-1", "one@example.com");
        let new_access = fake_jwt(serde_json::json!({
            "client_id": "app_test",
            "sub": "user-123",
            "exp": 4102449999_i64
        }));
        let updated = apply_token_refresh_response(
            &original,
            &serde_json::json!({
                "access_token": new_access,
                "refresh_token": "rt_new"
            }),
        )
        .unwrap();
        let auth: Value = serde_json::from_str(&updated).unwrap();

        assert_eq!(
            auth.pointer("/tokens/refresh_token")
                .and_then(Value::as_str),
            Some("rt_new")
        );
    }

    #[test]
    fn classifies_terminal_refresh_errors_as_relogin_required() {
        assert!(refresh_error_requires_relogin("refresh_token_reused"));
        assert!(refresh_error_requires_relogin(
            r#"{\"error\":\"invalid_grant\"}"#
        ));
        assert!(refresh_error_requires_relogin("token_invalidated"));
        assert!(!refresh_error_requires_relogin("network timeout"));
    }

    #[test]
    fn classifies_expired_and_invalid_oauth_profiles_but_not_api_profiles() {
        let mut expired = summarize_auth(&fake_auth("acc-1", "one@example.com")).unwrap();
        expired.access_token_exp = Some(1);
        assert!(profile_auth_is_expired_or_invalid(
            &expired,
            &UsageStats::default(),
            None,
        ));

        let valid = summarize_auth(&fake_auth("acc-1", "one@example.com")).unwrap();
        let invalid_usage = UsageStats {
            last_probe_status: Some("401".to_string()),
            ..UsageStats::default()
        };
        assert!(profile_auth_is_expired_or_invalid(
            &valid,
            &invalid_usage,
            None,
        ));

        let api_config = ApiProviderConfig {
            provider_id: "test".to_string(),
            base_url: DEFAULT_API_BASE_URL.to_string(),
            model: "test-model".to_string(),
            wire_api: "responses".to_string(),
        };
        assert!(!profile_auth_is_expired_or_invalid(
            &expired,
            &invalid_usage,
            Some(&api_config),
        ));
    }

    #[test]
    fn detects_usage_limits_from_nested_probe_body() {
        let body = serde_json::json!({
            "rate_limits": [
                {"window": "3h", "used": 12, "limit": 80, "remaining": 68, "reset_at": "2026-05-06T16:00:00Z"},
                {"period": "day", "usage": 30, "quota": 300, "available": 270}
            ]
        });

        let detected = detect_usage_limits(&body);

        assert_eq!(detected.len(), 2);
        assert!(
            detected.iter().any(|item| item.window == "hour"
                && item.used == Some(12)
                && item.limit == Some(80))
        );
        assert!(
            detected.iter().any(|item| item.window == "day"
                && item.used == Some(30)
                && item.limit == Some(300))
        );
    }

    #[test]
    fn detects_codex_wham_rate_limit_windows() {
        let body = serde_json::json!({
            "rate_limit": {
                "allowed": true,
                "limit_reached": false,
                "primary_window": {
                    "used_percent": 53,
                    "limit_window_seconds": 18000,
                    "reset_at": 1778051942
                },
                "secondary_window": {
                    "used_percent": 8,
                    "limit_window_seconds": 604800,
                    "reset_at": 1778638742
                }
            }
        });

        let detected = detect_usage_limits(&body);

        assert!(detected.iter().any(|item| {
            item.window == "5小时"
                && item.used_percent == Some(53)
                && item.remaining_percent == Some(47)
                && item.reset_at.is_some()
        }));
        assert!(detected.iter().any(|item| {
            item.window == "1周"
                && item.used_percent == Some(8)
                && item.remaining_percent == Some(92)
        }));
    }

    #[test]
    fn detects_weekly_primary_and_labels_unnamed_additional_window() {
        let mut body = serde_json::json!({
            "rate_limit": {
                "primary_window": { "used_percent": 12, "limit_window_seconds": 604800 },
                "secondary_window": null
            },
            "additional_rate_limits": [{
                "rate_limit": {
                    "primary_window": {
                        "used_percent": 100,
                        "limit_window_seconds": 18000,
                        "window": "5h",
                        "limit": 100,
                        "remaining": 0
                    }
                }
            }]
        });
        for label in [None, Some(""), Some("  ")] {
            if let Some(label) = label {
                body["additional_rate_limits"][0]["limit_name"] = serde_json::json!(label);
            }
            let detected = detect_usage_limits(&body);
            assert_eq!(detected.len(), 2);
            assert_eq!(detected[0].window, "1周");
            assert_eq!(detected[0].label.as_deref(), Some("1周"));
            assert_eq!(detected[0].remaining_percent, Some(88));
            assert_eq!(detected[1].window, "5小时");
            assert_eq!(detected[1].label.as_deref(), Some("专项额度 5小时"));
        }
    }

    #[test]
    fn detects_gpt_reserve_additional_rate_limit() {
        let body = serde_json::json!({
            "rate_limit": {
                "primary_window": { "used_percent": 0, "limit_window_seconds": 18000 },
                "secondary_window": { "used_percent": 39, "limit_window_seconds": 604800 }
            },
            "additional_rate_limits": [{
                "limit_name": "gpt-reserve",
                "metered_feature": "gpt-reserve",
                "rate_limit": {
                    "primary_window": {
                        "used_percent": 0,
                        "limit_window_seconds": 604800,
                        "reset_at": 1778638742
                    }
                }
            }]
        });

        let detected = detect_usage_limits(&body);
        assert!(detected.iter().any(|item| {
            item.label.as_deref() == Some("GPT reserve Weekly")
                && item.window == "1周"
                && item.remaining_percent == Some(100)
        }));
    }

    #[test]
    fn applies_available_usage_reset_count() {
        let mut key = [0u8; 32];
        OsRng.fill_bytes(&mut key);
        let mut profile = AccountProfile {
            id: "profile-1".to_string(),
            alias: "primary".to_string(),
            note: String::new(),
            enabled: true,
            priority: 100,
            cooldown_until: None,
            quota_rule: QuotaRule::default(),
            summary: summarize_auth(&fake_auth("acc-1", "one@example.com")).unwrap(),
            encrypted_auth_json: encrypt_secret(
                fake_auth("acc-1", "one@example.com").as_bytes(),
                &key,
            )
            .unwrap(),
            api_config: None,
            usage: UsageStats::default(),
            route_health: RouteHealth::default(),
            source_device_name: None,
            source_device_ip: None,
            created_at: now_string(),
            updated_at: now_string(),
        };
        let body = serde_json::json!({
            "plan_type": "plus",
            "rate_limit": { "allowed": true, "limit_reached": false },
            "rate_limit_reset_credits": {
                "available_count": 2,
                "expires_at": "2026-08-01T00:00:00Z"
            }
        });

        apply_usage_probe_body(&mut profile, &body);

        assert_eq!(profile.usage.available_reset_count, Some(2));
        assert_eq!(
            profile.usage.available_reset_expires_at.as_deref(),
            Some("2026-08-01T00:00:00Z")
        );
        assert_eq!(profile.summary.plan.as_deref(), Some("plus"));
    }

    #[test]
    fn applies_probe_body_to_profile_usage_and_rules() {
        let mut key = [0u8; 32];
        OsRng.fill_bytes(&mut key);
        let mut profile = AccountProfile {
            id: "profile-1".to_string(),
            alias: "primary".to_string(),
            note: String::new(),
            enabled: true,
            priority: 100,
            cooldown_until: None,
            quota_rule: QuotaRule::default(),
            summary: summarize_auth(&fake_auth("acc-1", "one@example.com")).unwrap(),
            encrypted_auth_json: encrypt_secret(
                fake_auth("acc-1", "one@example.com").as_bytes(),
                &key,
            )
            .unwrap(),
            api_config: None,
            usage: UsageStats::default(),
            route_health: RouteHealth::default(),
            source_device_name: None,
            source_device_ip: None,
            created_at: now_string(),
            updated_at: now_string(),
        };
        let body = serde_json::json!({
            "hourly": {"used": 9, "limit": 50},
            "daily": {"remaining": 120, "limit": 200, "reset_at": "2026-05-07T00:00:00Z"}
        });

        apply_usage_probe_body(&mut profile, &body);

        assert_eq!(profile.usage.hourly_used, 9);
        assert_eq!(profile.quota_rule.hourly_limit, Some(50));
        assert_eq!(profile.usage.daily_used, 80);
        assert_eq!(profile.quota_rule.daily_limit, Some(200));
        assert_eq!(profile.usage.detected_limits.len(), 2);
        assert!(
            profile
                .usage
                .detected_summary
                .as_deref()
                .unwrap()
                .contains("hour")
        );
    }

    #[test]
    fn write_store_without_new_event_does_not_replay_ghost_event_or_wake_runtime() {
        let dir = tempdir().unwrap();
        let mut store = AppStore::default();
        let profile = test_profile("profile-1", "acc-1", "one@example.com");
        store.profiles.push(profile);
        push_event(&mut store, "info", "初始事件-仅写一次");

        let first = write_store_in_dir(dir.path(), &store, None, None).unwrap();
        assert!(first.should_notify_runtime);
        assert!(first.has_profile_delta);
        assert_eq!(
            first.logged_events,
            vec![("info".to_string(), "初始事件-仅写一次".to_string())]
        );

        let log_path = app_log_path(dir.path(), Local::now());
        let count_exact_event = |needle: &str| -> usize {
            fs::read_to_string(&log_path)
                .unwrap_or_default()
                .lines()
                .filter_map(|line| serde_json::from_str::<Value>(line).ok())
                .filter(|row| row.get("message").and_then(Value::as_str) == Some(needle))
                .count()
        };
        assert_eq!(count_exact_event("初始事件-仅写一次"), 1);
        let lines_after_first = fs::read_to_string(&log_path).unwrap().lines().count();

        // 仅变更 last_probe_at，不追加新事件：不得复读旧 events[0]，也不得自唤醒 runtime
        store.profiles[0].usage.last_probe_at = Some("2026-08-01T00:05:00Z".to_string());
        let second = write_store_in_dir(dir.path(), &store, None, None).unwrap();
        assert!(!second.should_notify_runtime);
        assert!(!second.has_profile_delta);
        assert!(second.logged_events.is_empty());
        assert_eq!(second.trigger, "state_update");

        let third = write_store_in_dir(dir.path(), &store, Some("route_started"), None).unwrap();
        assert!(!third.should_notify_runtime);
        assert!(third.logged_events.is_empty());
        assert_eq!(third.trigger, "route_started");

        assert_eq!(count_exact_event("初始事件-仅写一次"), 1);
        if std::env::var("WISHBOX_DEBUG_STORE_LOG").ok().as_deref() != Some("1") {
            let lines_after_third = fs::read_to_string(&log_path).unwrap().lines().count();
            assert_eq!(lines_after_third, lines_after_first);
        }

        // 旧事件从 events[1] 前移到 events[0] 时同样不得复读
        let mut with_two = store.clone();
        push_event(&mut with_two, "info", "较新事件");
        let mut head_removed = with_two.clone();
        head_removed.events.remove(0);
        assert!(detect_new_events(Some(&with_two), &head_removed).is_empty());

        // settings 或 profile.enabled 变更时应当唤醒 runtime
        store.settings.auto_probe_enabled = false;
        let settings_write =
            write_store_in_dir(dir.path(), &store, Some("save_auto_settings"), None).unwrap();
        assert!(settings_write.should_notify_runtime);

        store.profiles[0].enabled = false;
        let toggle_write = write_store_in_dir(dir.path(), &store, None, None).unwrap();
        assert!(toggle_write.should_notify_runtime);

        // 确认提交后无残留唯一临时文件
        let stray_temps: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .filter(|entry| {
                entry
                    .file_name()
                    .to_str()
                    .is_some_and(|name| name.starts_with("store.json.tmp."))
            })
            .collect();
        assert!(stray_temps.is_empty());
    }

    #[test]
    fn auto_probe_dirty_check_ignores_last_probe_at_and_detects_material_changes() {
        let mut before = test_profile("profile-1", "acc-1", "one@example.com");
        before.usage.last_probe_at = Some("2026-08-01T00:00:00Z".to_string());
        before.usage.last_probe_status = Some("200".to_string());
        before.usage.detected_limits = vec![DetectedLimit {
            window: "5小时".to_string(),
            used: None,
            limit: None,
            remaining: None,
            used_percent: Some(20),
            remaining_percent: Some(80),
            reset_at: Some("2026-08-01T05:00:00Z".to_string()),
            label: Some("5小时".to_string()),
        }];

        let mut timestamp_only = before.clone();
        timestamp_only.usage.last_probe_at = Some("2026-08-01T00:05:00Z".to_string());
        timestamp_only.updated_at = "2026-08-01T00:05:00Z".to_string();
        assert!(!usage::usage_materially_changed(
            &before.usage,
            &timestamp_only.usage
        ));
        assert!(!usage::profile_probe_materially_changed(
            &before,
            &timestamp_only
        ));

        let mut quota_changed = before.clone();
        quota_changed.usage.detected_limits[0].used_percent = Some(35);
        quota_changed.usage.detected_limits[0].remaining_percent = Some(65);
        assert!(usage::profile_probe_materially_changed(
            &before,
            &quota_changed
        ));

        let mut status_changed = before.clone();
        status_changed.usage.last_probe_status = Some("401".to_string());
        assert!(usage::profile_probe_materially_changed(
            &before,
            &status_changed
        ));

        let mut error_changed = before.clone();
        error_changed.usage.last_error = Some("HTTP 401".to_string());
        assert!(usage::profile_probe_materially_changed(
            &before,
            &error_changed
        ));

        let mut plan_changed = before.clone();
        plan_changed.summary.plan = Some("pro".to_string());
        assert!(usage::profile_probe_materially_changed(
            &before,
            &plan_changed
        ));
    }

    #[test]
    fn cleanup_expired_app_logs_removes_only_files_older_than_retention() {
        let dir = tempdir().unwrap();
        for name in [
            "app-2026-07-19.jsonl",
            "app-2026-07-20.jsonl",
            "app-2026-07-21.jsonl",
            "app-2026-07-28.jsonl",
            "app-not-a-date.jsonl",
            "other.jsonl",
        ] {
            fs::write(dir.path().join(name), "{}\n").unwrap();
        }
        let today = chrono::NaiveDate::from_ymd_opt(2026, 7, 28).unwrap();
        let removed = cleanup_expired_app_logs_in_dir(dir.path(), today, 7);
        assert_eq!(removed, 2);
        assert!(!dir.path().join("app-2026-07-19.jsonl").exists());
        assert!(!dir.path().join("app-2026-07-20.jsonl").exists());
        assert!(dir.path().join("app-2026-07-21.jsonl").exists());
        assert!(dir.path().join("app-2026-07-28.jsonl").exists());
        assert!(dir.path().join("app-not-a-date.jsonl").exists());
        assert!(dir.path().join("other.jsonl").exists());
    }

    #[test]
    fn switch_diagnostics_rotates_to_single_backup_when_exceeding_limit() {
        let dir = tempdir().unwrap();
        let path = dir.path().join(SWITCH_DIAGNOSTICS_FILE);
        let backup = dir.path().join("switch-diagnostics.log.1");

        append_switch_diagnostic_line(&path, &serde_json::json!({"seq": 1, "pad": "aaaaaaaaaa"}), 16)
            .unwrap();
        assert!(!backup.exists());

        append_switch_diagnostic_line(&path, &serde_json::json!({"seq": 2}), 16).unwrap();
        assert!(backup.exists());
        assert!(fs::read_to_string(&backup).unwrap().contains("\"seq\":1"));
        assert!(fs::read_to_string(&path).unwrap().contains("\"seq\":2"));
    }

    #[test]
    fn non_2xx_probe_uses_warn_level_and_preserves_last_error() {
        assert_eq!(usage::probe_http_event_level(200), "info");
        assert_eq!(usage::probe_http_event_level(204), "info");
        assert_eq!(usage::probe_http_event_level(302), "warn");
        assert_eq!(usage::probe_http_event_level(401), "warn");
        assert_eq!(usage::probe_http_event_level(403), "warn");
        assert_eq!(usage::probe_http_event_level(429), "warn");
        assert_eq!(usage::probe_http_event_level(500), "warn");

        let mut profile = test_profile("profile-1", "acc-1", "one@example.com");
        profile.usage.detected_summary = Some("5小时: 剩余 80% · 12:00".to_string());
        profile.usage.reset_lowest_remaining_percent = Some(80);
        let err_body = serde_json::json!({ "detail": "Unauthorized" });

        let usable = usage::apply_oauth_http_probe_to_profile(
            &mut profile,
            401,
            None,
            Some(br#"{"detail":"Unauthorized"}"#),
            Some(&err_body),
            "2026-08-01T00:01:00Z".to_string(),
            1_785_542_460_000,
        );
        assert!(!usable);
        assert_eq!(profile.usage.last_probe_status.as_deref(), Some("401"));
        assert_eq!(profile.usage.last_error.as_deref(), Some("HTTP 401"));
        assert!(profile.usage.reset_lowest_remaining_percent.is_none());
        assert_eq!(
            profile.usage.detected_summary.as_deref(),
            Some("5小时: 剩余 80% · 12:00")
        );

        let ok_body = serde_json::json!({
            "plan_type": "plus",
            "rate_limit": {
                "primary_window": { "used_percent": 15, "limit_window_seconds": 18000 }
            }
        });
        let _ = usage::apply_oauth_http_probe_to_profile(
            &mut profile,
            200,
            None,
            None,
            Some(&ok_body),
            "2026-08-01T00:06:00Z".to_string(),
            1_785_542_760_000,
        );
        assert_eq!(profile.usage.last_probe_status.as_deref(), Some("200"));
        assert!(profile.usage.last_error.is_none());
    }

    #[test]
    fn default_auto_probe_interval_is_300_and_keeps_legacy_60_from_disk() {
        assert_eq!(AppSettings::default().auto_probe_interval_secs, 300);
        let legacy: AppStore = serde_json::from_str(
            r#"{"settings":{"codexHome":null,"currentProfileId":null,"autoSwitchEnabled":true,"autoProbeIntervalSecs":60}}"#,
        )
        .unwrap();
        assert_eq!(legacy.settings.auto_probe_interval_secs, 60);
        let missing: AppStore = serde_json::from_str(
            r#"{"settings":{"codexHome":null,"currentProfileId":null,"autoSwitchEnabled":true}}"#,
        )
        .unwrap();
        assert_eq!(missing.settings.auto_probe_interval_secs, 300);
    }

    #[test]
    fn cross_platform_codex_config_detection_works() {
        let win_cfg = r#"
model = "gpt-6.2-sol"
[windows]
sandbox = "elevated"
[projects.'H:\taptap\TapGarden']
trust_level = "trusted"
"#;
        let mac_cfg = r#"
model = "gpt-6.2-sol"
base_url = "http://127.0.0.1:1455/v1"
source = "https://github.com/xiaoyinge/codex-purge.git"
trusted_hash = "sha256:59a36501523d6a8b"
[projects."/Users/admin/Desktop/cloud-en"]
trust_level = "trusted"
"#;
        assert!(is_cross_platform_codex_config(win_cfg, false));
        assert!(!is_cross_platform_codex_config(win_cfg, true));
        assert!(!is_cross_platform_codex_config(mac_cfg, false));
        assert!(is_cross_platform_codex_config(mac_cfg, true));
        assert!(is_cross_platform_codex_config(
            "command = 'C:\\Program Files\\nodejs\\node.exe'",
            false
        ));
    }
}
