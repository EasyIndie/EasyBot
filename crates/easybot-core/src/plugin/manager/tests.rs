use super::*;
use crate::plugin::registry::types::{
    PluginArtifact, PluginCatalog, PluginRegistryError, PluginRequirements,
};
use crate::plugin::signing::{
    SIGNATURE_SCHEMA_VERSION, encode_public_key, generate_keypair, sign_artifact,
};
use async_trait::async_trait;

/// 内存注册表（无网络）：返回固定目录/版本/产物字节
struct TestRegistry {
    catalog: PluginCatalog,
    versions: Vec<PluginVersionMeta>,
    artifact_bytes: Vec<u8>,
}

#[async_trait]
impl PluginRegistry for TestRegistry {
    async fn catalog(&self) -> Result<PluginCatalog, PluginRegistryError> {
        Ok(self.catalog.clone())
    }
    async fn versions_for(
        &self,
        _source: &PluginSource,
        _limit: usize,
    ) -> Result<Vec<PluginVersionMeta>, PluginRegistryError> {
        Ok(self.versions.clone())
    }
    async fn download(
        &self,
        _artifact: &PluginArtifact,
        dest: &Path,
    ) -> Result<(), PluginRegistryError> {
        std::fs::write(dest, &self.artifact_bytes)?;
        Ok(())
    }
}

fn temp_home(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("plugin-manager-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

async fn manager_with(plugins_dir: PathBuf, registry: TestRegistry) -> Arc<PluginManager> {
    let config = Arc::new(RwLock::new(PluginConfig::default()));
    let manager = Arc::new(
        PluginManager::new(
            plugins_dir,
            config,
            Arc::new(AdapterManager::new()),
            Arc::new(EventBus::new()),
            false,
        )
        .await,
    );
    manager.set_registry_sources(vec![Arc::new(registry)]).await;
    manager
}

/// 构造一个已签名的插件版本元数据（产物字节 = b"plugin-bytes"）
fn signed_meta(
    name: &str,
    version: &str,
    publisher: &str,
    trusted: bool,
) -> (PluginVersionMeta, TestRegistry, String) {
    let (signing, verifying) = generate_keypair();
    let pk_b64 = encode_public_key(&verifying);
    let data = b"plugin-bytes".to_vec();
    let sig = sign_artifact(&data, &signing);
    let sha = crate::updater::github::sha256_hex_bytes(&data);
    let triple = current_target_triple().unwrap().to_string();

    let source = PluginSource {
        name: name.into(),
        publisher: publisher.into(),
        owner: "EasyIndie".into(),
        repo: format!("easybot-plugin-{name}"),
        display_name: Some(name.to_string()),
        description: Some("test".into()),
        tags: vec![],
        verified: trusted,
    };
    let artifact = PluginArtifact {
        url: format!(
            "https://github.com/EasyIndie/easybot-plugin-{name}/releases/download/v{version}/lib{name}.so"
        ),
        size: data.len() as u64,
        sha256: sha.clone(),
        signature: Some(sig),
        public_key: Some(pk_b64.clone()),
        library: Some(format!("lib{name}.so")),
    };
    let mut artifacts = HashMap::new();
    artifacts.insert(triple, artifact);

    let meta = PluginVersionMeta {
        schema_version: 1,
        name: name.into(),
        version: version.into(),
        sdk_version: 1,
        publisher: publisher.into(),
        tag: format!("v{version}"),
        channel: PluginChannel::Stable,
        requires: None,
        deprecated: false,
        kind: None,
        changelog: None,
        artifacts,
    };
    let catalog = PluginCatalog {
        schema_version: 1,
        plugins: vec![source],
    };
    let registry = TestRegistry {
        catalog,
        versions: vec![meta.clone()],
        artifact_bytes: data,
    };
    (meta, registry, pk_b64)
}

#[tokio::test]
async fn test_install_requires_trust_then_succeeds() {
    let home = temp_home("install");
    let plugins = home.join("plugins");
    let (_, registry, pk_b64) = signed_meta("slack", "1.0.0", "easybot", false);
    let manager = manager_with(plugins.clone(), registry).await;

    // 未受信任发布者 → needs_trust（非错误）
    let outcome = manager
        .install(InstallRequest {
            qualified: "easybot/slack".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(outcome.needs_trust);
    assert!(
        !plugins.join("slack").exists(),
        "trust not granted → no install"
    );

    // 用户显式 trust 后安装成功
    let outcome = manager
        .install(InstallRequest {
            qualified: "easybot/slack".into(),
            trust: true,
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(!outcome.needs_trust);
    assert!(!outcome.upgraded);

    let dir = plugins.join("slack");
    assert!(dir.join("plugin.yaml").exists());
    assert!(dir.join("plugin.sig.json").exists());
    assert!(dir.join("libslack.so").exists());
    assert_eq!(
        std::fs::read(dir.join("libslack.so")).unwrap(),
        b"plugin-bytes"
    );

    // trust: true 是**一次性确认**，不写入 `.trust`（显式 plugin trust 才写）
    assert!(
        !manager
            .trust_store()
            .read()
            .unwrap()
            .is_trusted("easybot", &pk_b64),
        "install --yes must NOT auto-write .trust (explicit plugin trust required)"
    );

    // list_installed 展示签名有效
    let listed = manager.list_installed().await;
    assert_eq!(listed.len(), 1);
    let p = &listed[0];
    assert_eq!(p.name, "slack");
    assert!(p.signed);
    assert_eq!(p.signature_valid, Some(true));
    assert_eq!(p.publisher.as_deref(), Some("easybot"));

    let _ = std::fs::remove_dir_all(&home);
}

#[tokio::test]
async fn test_install_downgrade_rejected_and_uninstall() {
    let home = temp_home("uninstall");
    let plugins = home.join("plugins");
    let (_, registry, _pk) = signed_meta("slack", "1.0.0", "easybot", true);
    let manager = manager_with(plugins.clone(), registry).await;
    manager
        .install(InstallRequest {
            qualified: "easybot/slack".into(),
            trust: true,
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(plugins.join("slack").exists());

    // 再次安装同版本 → AlreadyInstalled
    let err = manager
        .install(InstallRequest {
            qualified: "slack".into(),
            trust: true,
            ..Default::default()
        })
        .await
        .unwrap_err();
    assert!(matches!(err, PluginManagerError::AlreadyInstalled(_)));

    // 降级到 0.9.0 → 拒绝
    let (_, reg_old, _) = signed_meta("slack", "0.9.0", "easybot", true);
    let manager_old = manager_with(plugins.clone(), reg_old).await;
    let err = manager_old
        .install(InstallRequest {
            qualified: "slack".into(),
            trust: true,
            ..Default::default()
        })
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        PluginManagerError::DowngradeNotAllowed { .. }
    ));

    // 卸载
    manager_old.uninstall("slack").await.unwrap();
    assert!(!plugins.join("slack").exists());

    let _ = std::fs::remove_dir_all(&home);
}

#[tokio::test]
async fn test_update_pins_current_version_by_default() {
    let home = temp_home("update");
    let plugins = home.join("plugins");
    let (_, registry, pk_b64) = signed_meta("slack", "1.0.0", "easybot", true);
    let manager = manager_with(plugins.clone(), registry).await;
    manager
        .install(InstallRequest {
            qualified: "slack".into(),
            trust: true,
            ..Default::default()
        })
        .await
        .unwrap();
    // 显式信任发布者（更新不自动写 .trust，且同密钥才通过）
    manager.trust_publisher("easybot", &pk_b64).await.unwrap();

    // 默认 pin 当前版本：同版本重拉（重建刷新），不跨版本
    let outcome = manager
        .update("slack", UpdateOptions::default())
        .await
        .unwrap();
    assert_eq!(outcome.version, "1.0.0");
    assert!(!outcome.needs_trust);

    // 注册表只有 1.0.0 时 --latest 视为已最新
    let err = manager
        .update(
            "slack",
            UpdateOptions {
                latest: true,
                channel: None,
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(err, PluginManagerError::AlreadyInstalled(_)));

    let _ = std::fs::remove_dir_all(&home);
}

#[tokio::test]
async fn test_update_accepts_qualified_name() {
    let home = temp_home("update-qualified");
    let plugins = home.join("plugins");
    let (_, registry, pk_b64) = signed_meta("slack", "1.0.0", "easybot", true);
    let manager = manager_with(plugins.clone(), registry).await;
    manager
        .install(InstallRequest {
            qualified: "slack".into(),
            trust: true,
            ..Default::default()
        })
        .await
        .unwrap();
    manager.trust_publisher("easybot", &pk_b64).await.unwrap();

    // 与 install/info 一致：update 也接受 `publisher/name`
    let outcome = manager
        .update("easybot/slack", UpdateOptions::default())
        .await
        .unwrap();
    assert_eq!(outcome.version, "1.0.0");
    // publisher 不匹配 → 明确 NotFound，不会误更新
    assert!(
        manager
            .update("other/slack", UpdateOptions::default())
            .await
            .is_err()
    );

    let _ = std::fs::remove_dir_all(&home);
}

#[tokio::test]
async fn test_update_key_rotation_requires_re_trust() {
    let home = temp_home("update-key-rotation");
    let plugins = home.join("plugins");
    let (_, registry, pk_a) = signed_meta("slack", "1.0.0", "easybot", true);
    let manager = manager_with(plugins.clone(), registry).await;
    manager
        .install(InstallRequest {
            qualified: "slack".into(),
            trust: true,
            ..Default::default()
        })
        .await
        .unwrap();
    // 显式信任密钥 A
    manager.trust_publisher("easybot", &pk_a).await.unwrap();

    // 发布者换了签名密钥（密钥轮换/泄露）：signed_meta 每次生成独立密钥对，
    // v2.0.0 用的是另一把密钥 B → 同发布者信任不再成立 → 更新需重新信任
    let (_, reg_v2, _pk_b) = signed_meta("slack", "2.0.0", "easybot", true);
    manager.set_registry_sources(vec![Arc::new(reg_v2)]).await;
    let outcome = manager
        .update(
            "slack",
            UpdateOptions {
                latest: true,
                channel: None,
            },
        )
        .await
        .unwrap();
    assert!(
        outcome.needs_trust,
        "changed signing key must require explicit re-trust"
    );
    // needs_trust 在落位前返回 → 已装的 v1.0.0 目录保持原样（未被 v2 覆盖）
    assert_eq!(
        manager
            .read_installed_manifest("slack")
            .await
            .unwrap()
            .unwrap()
            .version,
        "1.0.0"
    );

    let _ = std::fs::remove_dir_all(&home);
}

#[tokio::test]
async fn test_set_enabled_and_requires_easybot_gate() {
    let home = temp_home("enabled");
    let plugins = home.join("plugins");
    let (mut meta, registry, _pk) = signed_meta("slack", "1.0.0", "easybot", true);
    // requires 不满足 → 拒绝安装
    meta.requires = Some(PluginRequirements {
        easybot: Some(">=99.0.0".into()),
    });
    let manager = manager_with(
        plugins.clone(),
        TestRegistry {
            catalog: registry.catalog,
            versions: vec![meta],
            artifact_bytes: registry.artifact_bytes,
        },
    )
    .await;
    let err = manager
        .install(InstallRequest {
            qualified: "slack".into(),
            trust: true,
            ..Default::default()
        })
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        PluginManagerError::EasyBotVersionRequirement { .. }
    ));

    // 满足 requires 后安装，然后禁用/启用
    let (_, registry, _) = signed_meta("slack", "1.0.0", "easybot", true);
    let manager = manager_with(plugins.clone(), registry).await;
    manager
        .install(InstallRequest {
            qualified: "slack".into(),
            trust: true,
            ..Default::default()
        })
        .await
        .unwrap();

    manager.set_enabled("slack", false).await.unwrap();
    let listed = manager.list_installed().await;
    assert!(!listed[0].enabled);

    // v1.1 起 `enable` 立即生效（不再「下次启动生效」）：测试产物是假字节，
    // 无法作为插件可执行文件加载 → 必须返回错误并**回滚清单**，
    // 不能出现「清单说 enabled、实际没运行」。
    manager.set_enabled("slack", true).await.unwrap_err();
    let listed = manager.list_installed().await;
    assert!(!listed[0].enabled, "启用失败必须回滚清单为 disabled");

    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn test_scan_unverified_detects_unsigned_tampered_and_untrusted() {
    let home = temp_home("scan");
    let plugins = home.join("plugins");
    std::fs::create_dir_all(&plugins).unwrap();

    // 空目录 + 松散文件 + 点目录 → 不报告
    std::fs::write(plugins.join("stray.so"), b"junk").unwrap();
    std::fs::create_dir_all(plugins.join(".marketplace")).unwrap();
    let empty = scan_unverified(&plugins, &PluginConfig::default(), &TrustStore::default());
    assert!(empty.is_empty(), "{empty:?}");

    // 已签名 + 配置 trusted_publishers 受信任 → 通过
    let (signing, verifying) = generate_keypair();
    let pk = encode_public_key(&verifying);
    let mut cfg = PluginConfig::default();
    cfg.trusted_publishers.insert("pub-a".into(), pk.clone());
    let trusted_dir = plugins.join("trusted-plugin");
    std::fs::create_dir_all(&trusted_dir).unwrap();
    std::fs::write(
        trusted_dir.join("plugin.yaml"),
        "name: trusted-plugin\nsdk_version: 1\nlibrary: libtrusted.so\n",
    )
    .unwrap();
    std::fs::write(trusted_dir.join("libtrusted.so"), b"plugin-bytes").unwrap();
    let sig = PluginSignature {
        schema_version: SIGNATURE_SCHEMA_VERSION,
        name: "trusted-plugin".into(),
        version: "1.0.0".into(),
        publisher: "pub-a".into(),
        artifact: "libtrusted.so".into(),
        signature: sign_artifact(b"plugin-bytes", &signing),
        public_key: pk.clone(),
    };
    sig.write_to(&trusted_dir.join("plugin.sig.json")).unwrap();
    assert!(scan_unverified(&plugins, &cfg, &TrustStore::default()).is_empty());

    // 未签名插件 → 报告缺签名
    let unsigned_dir = plugins.join("unsigned-plugin");
    std::fs::create_dir_all(&unsigned_dir).unwrap();
    std::fs::write(
        unsigned_dir.join("plugin.yaml"),
        "name: unsigned-plugin\nsdk_version: 1\n",
    )
    .unwrap();
    let out = scan_unverified(&plugins, &cfg, &TrustStore::default());
    let (name, reason) = out.iter().find(|(n, _)| n == "unsigned-plugin").unwrap();
    assert_eq!(name, "unsigned-plugin");
    assert!(reason.contains("sig"), "{reason}");

    // 已签名但发布者未受信任 → 报告（用独立密钥对，签名本身有效）
    let (other_signing, other_verifying) = generate_keypair();
    let untrusted_dir = plugins.join("untrusted-plugin");
    std::fs::create_dir_all(&untrusted_dir).unwrap();
    std::fs::write(
        untrusted_dir.join("plugin.yaml"),
        "name: untrusted-plugin\nsdk_version: 1\nlibrary: libu.so\n",
    )
    .unwrap();
    std::fs::write(untrusted_dir.join("libu.so"), b"plugin-bytes").unwrap();
    let sig = PluginSignature {
        schema_version: SIGNATURE_SCHEMA_VERSION,
        name: "untrusted-plugin".into(),
        version: "1.0.0".into(),
        publisher: "pub-b".into(),
        artifact: "libu.so".into(),
        signature: sign_artifact(b"plugin-bytes", &other_signing),
        public_key: encode_public_key(&other_verifying),
    };
    sig.write_to(&untrusted_dir.join("plugin.sig.json"))
        .unwrap();
    let out = scan_unverified(&plugins, &cfg, &TrustStore::default());
    let (_, reason) = out.iter().find(|(n, _)| n == "untrusted-plugin").unwrap();
    assert!(reason.contains("not trusted"), "{reason}");

    // 篡改入口文件 → 验签失败
    std::fs::write(untrusted_dir.join("libu.so"), b"tampered-bytes").unwrap();
    let out = scan_unverified(&plugins, &cfg, &TrustStore::default());
    let (_, reason) = out.iter().find(|(n, _)| n == "untrusted-plugin").unwrap();
    assert!(reason.contains("verification failed"), "{reason}");

    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn test_scan_unverified_skips_disabled_plugins() {
    let home = temp_home("scan-disabled");
    let plugins = home.join("plugins");
    std::fs::create_dir_all(&plugins).unwrap();

    // 故意禁用的未签名插件 → 不报告（不加载 → 无需验签）
    let disabled_dir = plugins.join("disabled-plugin");
    std::fs::create_dir_all(&disabled_dir).unwrap();
    std::fs::write(
        disabled_dir.join("plugin.yaml"),
        "name: disabled-plugin\nsdk_version: 1\nenabled: false\n",
    )
    .unwrap();

    let out = scan_unverified(&plugins, &PluginConfig::default(), &TrustStore::default());
    assert!(out.is_empty(), "{out:?}");

    // 同目录启用 → 缺签名被报告
    std::fs::write(
        disabled_dir.join("plugin.yaml"),
        "name: disabled-plugin\nsdk_version: 1\n",
    )
    .unwrap();
    let out = scan_unverified(&plugins, &PluginConfig::default(), &TrustStore::default());
    assert!(out.iter().any(|(n, _)| n == "disabled-plugin"), "{out:?}");

    let _ = std::fs::remove_dir_all(&home);
}

#[tokio::test]
async fn test_explicit_trust_writes_trust_store() {
    let home = temp_home("trust-explicit");
    let plugins = home.join("plugins");
    let (_, registry, pk_b64) = signed_meta("slack", "1.0.0", "easybot", false);
    let manager = manager_with(plugins.clone(), registry).await;

    // 安装不写 .trust
    manager
        .install(InstallRequest {
            qualified: "easybot/slack".into(),
            trust: true,
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(
        !manager
            .trust_store()
            .read()
            .unwrap()
            .is_trusted("easybot", &pk_b64)
    );

    // 显式 plugin trust → 写入 .trust 且落盘
    manager.trust_publisher("easybot", &pk_b64).await.unwrap();
    assert!(
        manager
            .trust_store()
            .read()
            .unwrap()
            .is_trusted("easybot", &pk_b64)
    );
    let on_disk = TrustStore::load(&plugins.join(".trust"));
    assert!(on_disk.is_trusted("easybot", &pk_b64));

    let _ = std::fs::remove_dir_all(&home);
}

#[tokio::test]
async fn test_install_from_file_validates_library_and_requires() {
    let home = temp_home("install-file");
    let plugins = home.join("plugins");
    let (_, registry, _) = signed_meta("slack", "1.0.0", "easybot", true);
    let manager = manager_with(plugins.clone(), registry).await;

    let src = home.join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("libslack.so"), b"plugin-bytes").unwrap();
    std::fs::write(
        src.join("plugin.yaml"),
        "name: slack\nsdk_version: 1\nlibrary: libslack.so\nrequires:\n  easybot: \">=99.0.0\"\n",
    )
    .unwrap();

    // requires 不满足 → 拒绝
    let err = manager
        .install(InstallRequest {
            qualified: "slack".into(),
            file: Some(src.clone()),
            ..Default::default()
        })
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        PluginManagerError::EasyBotVersionRequirement { .. }
    ));

    // library 路径穿越 → 拒绝
    std::fs::write(
        src.join("plugin.yaml"),
        "name: slack\nsdk_version: 1\nlibrary: ../../etc/passwd\n",
    )
    .unwrap();
    let err = manager
        .install(InstallRequest {
            qualified: "slack".into(),
            file: Some(src.clone()),
            ..Default::default()
        })
        .await
        .unwrap_err();
    assert!(
        matches!(err, PluginManagerError::InvalidLibrary(_)),
        "{err:?}"
    );

    // 合法输入（签名 + 已信任发布者）→ 安装成功
    let (signing, verifying) = generate_keypair();
    let pk_b64 = encode_public_key(&verifying);
    let sig = PluginSignature {
        schema_version: SIGNATURE_SCHEMA_VERSION,
        name: "slack".into(),
        version: "0.1.0".into(),
        publisher: "easybot".into(),
        artifact: "libslack.so".into(),
        signature: sign_artifact(b"plugin-bytes", &signing),
        public_key: pk_b64.clone(),
    };
    sig.write_to(&src.join("plugin.sig.json")).unwrap();
    manager.trust_publisher("easybot", &pk_b64).await.unwrap();
    std::fs::write(
        src.join("plugin.yaml"),
        "name: slack\nsdk_version: 1\nlibrary: libslack.so\n",
    )
    .unwrap();
    let outcome = manager
        .install(InstallRequest {
            qualified: "slack".into(),
            file: Some(src),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(!outcome.needs_trust);
    assert!(plugins.join("slack").join("libslack.so").exists());

    let _ = std::fs::remove_dir_all(&home);
}

#[tokio::test]
async fn revoke_rotate_and_revocation_list_wiring() {
    use crate::plugin::signing::revocation::{RevocationList, RevocationRecord};
    use crate::plugin::signing::rotation::RotationStatement;

    let dir = temp_home("a2-trust");
    let manager = manager_with(
        dir.clone(),
        TestRegistry {
            catalog: PluginCatalog {
                schema_version: 1,
                plugins: vec![],
            },
            versions: vec![],
            artifact_bytes: vec![],
        },
    )
    .await;

    let (old_sk, old_vk) = generate_keypair();
    let (new_sk, new_vk) = generate_keypair();
    let (official_sk, official_vk) = generate_keypair();
    let old_pk = encode_public_key(&old_vk);
    let new_pk = encode_public_key(&new_vk);
    let official_pk = encode_public_key(&official_vk);

    manager.trust_publisher("pub-a", &old_pk).await.unwrap();
    assert!(manager.is_publisher_trusted("pub-a", &old_pk).await);

    // 轮换：双重证明通过 → 新钥生效、旧钥撤销
    let stmt = RotationStatement::create("pub-a", &old_sk, &new_sk, "2026-12-14T00:00:00Z");
    manager
        .rotate_key("pub-a", &old_pk, &new_pk, &stmt)
        .await
        .unwrap();
    assert!(manager.is_publisher_trusted("pub-a", &new_pk).await);
    assert!(!manager.is_publisher_trusted("pub-a", &old_pk).await);
    assert!(manager.is_key_revoked("pub-a", &old_pk));

    // 轮换声明未通过双重证明 → 拒绝
    let mut bad = stmt.clone();
    bad.new_signature = bad.old_signature.clone();
    assert!(
        manager
            .rotate_key("pub-a", &old_pk, &new_pk, &bad)
            .await
            .is_err()
    );

    // 撤销新钥 → 不再受信任
    manager.revoke_key("pub-a", &new_pk).await.unwrap();
    assert!(!manager.is_publisher_trusted("pub-a", &new_pk).await);

    // 撤销列表导入 + 防回滚
    let mut list = RevocationList {
        schema_version: 1,
        generated_at: "2026-12-01T00:00:00Z".into(),
        expires_at: "2027-12-01T00:00:00Z".into(),
        sequence_number: 5,
        records: vec![RevocationRecord {
            publisher: "pub-x".into(),
            key_fingerprint: crate::plugin::signing::public_key_fingerprint(&new_pk),
            revoked_at: "2026-12-01T00:00:00Z".into(),
            reason: "leak".into(),
        }],
        signature: String::new(),
    };
    list.sign(&official_sk);
    let outcome = manager.import_revocation_list(&list, &official_pk).unwrap();
    assert_eq!(outcome.accepted_sequence, 5);
    assert!(manager.is_key_revoked("pub-x", &new_pk));

    // 回滚列表（序号更小）必须被拒绝
    let mut rollback = list.clone();
    rollback.sequence_number = 4;
    rollback.sign(&official_sk);
    assert!(
        manager
            .import_revocation_list(&rollback, &official_pk)
            .is_err()
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn rules_pack_installed_through_plugin_manager() {
    let dir = temp_home("a4-rules");
    let manager = manager_with(
        dir.clone(),
        TestRegistry {
            catalog: PluginCatalog {
                schema_version: 1,
                plugins: vec![],
            },
            versions: vec![],
            artifact_bytes: vec![],
        },
    )
    .await;

    let src = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/rules/rule-pack");
    let req = InstallRequest {
        qualified: "sensitive-words".into(),
        file: Some(src),
        ..Default::default()
    };
    let outcome = manager.install(req).await.expect("install rules pack");
    assert_eq!(outcome.name, "sensitive-words");
    assert!(
        outcome.platform.is_none(),
        "rules pack must not register adapter platform"
    );

    let installed = manager.list_installed().await;
    let pack = installed
        .iter()
        .find(|p| p.name == "sensitive-words")
        .expect("listed");
    assert_eq!(pack.kind, "rules");
    assert!(pack.enabled);

    // RulesEngine 能发现 plugins/<pack>/rules/*.yaml（kind: rules）
    let engine = crate::rules::RulesEngine::new(dir.join("rules"));
    let info = engine.load_now();
    assert!(
        info.packs.iter().any(|p| p.name == "sensitive-words"),
        "engine must discover rule pack installed via plugin manager: {:?}",
        info
    );

    // enabled 开关对规则包可用（无适配器启停）：禁用后引擎不再加载该包，启用后恢复
    let enabled = manager.set_enabled("sensitive-words", false).await.unwrap();
    assert!(!enabled);
    let info = engine.load_now();
    assert!(
        !info.packs.iter().any(|p| p.name == "sensitive-words"),
        "disabled rule pack must not be loaded: {:?}",
        info.packs
    );
    let enabled = manager.set_enabled("sensitive-words", true).await.unwrap();
    assert!(enabled);
    let info = engine.load_now();
    assert!(info.packs.iter().any(|p| p.name == "sensitive-words"));

    // 非法规则包（rules 校验失败）必须被拒绝
    let bad = dir.join("bad-pack");
    std::fs::create_dir_all(bad.join("rules")).unwrap();
    std::fs::write(
        bad.join("plugin.yaml"),
        "name: bad-pack\nversion: 1.0.0\nkind: rules\nsdk_version: 1\n",
    )
    .unwrap();
    std::fs::write(
        bad.join("rules/x.yaml"),
        "name: bad-pack\nversion: 1.0.0\nrulesSchemaVersion: 1\nmode: guard\nrules:\n  - id: r1\n    actions:\n      - type: rewrite\n        text: x\n",
    )
    .unwrap();
    let req = InstallRequest {
        qualified: "bad-pack".into(),
        file: Some(bad),
        ..Default::default()
    };
    assert!(
        manager.install(req).await.is_err(),
        "invalid rules pack must be rejected"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn revocation_list_refresh_verifies_signature_and_applies_anti_rollback() {
    use crate::plugin::signing::revocation::{RevocationList, RevocationRecord};
    use wiremock::matchers::{method as m_method, path as m_path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let mock = MockServer::start().await;
    let (sk, vk) = generate_keypair();
    let pk = encode_public_key(&vk);
    let mut list = RevocationList {
        schema_version: 1,
        generated_at: "2026-12-01T00:00:00Z".into(),
        expires_at: "2099-01-01T00:00:00Z".into(),
        sequence_number: 7,
        records: vec![RevocationRecord {
            publisher: "pub-x".into(),
            key_fingerprint: crate::plugin::signing::public_key_fingerprint(&pk),
            revoked_at: "2026-12-01T00:00:00Z".into(),
            reason: "leak".into(),
        }],
        signature: String::new(),
    };
    list.sign(&sk);
    Mock::given(m_method("GET"))
        .and(m_path("/revocations.json"))
        .respond_with(
            ResponseTemplate::new(200).set_body_string(serde_json::to_string(&list).unwrap()),
        )
        .mount(&mock)
        .await;

    let home = temp_home("revocations");
    let plugins = home.join("plugins");
    let mut cfg = PluginConfig::default();
    cfg.trusted_publishers.insert("official".into(), pk.clone());
    cfg.revocation_list_url = Some(format!("{}/revocations.json", mock.uri()));
    cfg.revocation_publisher = "official".into();
    let manager = Arc::new(
        PluginManager::new(
            plugins.clone(),
            Arc::new(RwLock::new(cfg)),
            Arc::new(AdapterManager::new()),
            Arc::new(EventBus::new()),
            false,
        )
        .await,
    );

    let outcome = manager.refresh_revocations().await.unwrap();
    assert_eq!(outcome.accepted_sequence, 7);
    assert_eq!(outcome.added, 1);
    assert!(!outcome.stale);
    assert!(manager.is_key_revoked("pub-x", &pk));
    let status = manager.revocation_status();
    assert_eq!(status.accepted_sequence, 7);
    assert_eq!(status.revoked_count, 1);
    assert!(!status.stale);
    // 宽松信任：is_publisher_trusted 先判撤销 → 永不信任
    assert!(manager.is_key_revoked("pub-x", &pk));

    // 篡改后未重签 → 验签失败拒绝
    let mut tampered = list.clone();
    tampered.sequence_number = 9;
    let mock2 = MockServer::start().await;
    Mock::given(m_method("GET"))
        .and(m_path("/revocations.json"))
        .respond_with(
            ResponseTemplate::new(200).set_body_string(serde_json::to_string(&tampered).unwrap()),
        )
        .mount(&mock2)
        .await;
    let mut cfg2 = PluginConfig::default();
    cfg2.trusted_publishers
        .insert("official".into(), pk.clone());
    cfg2.revocation_list_url = Some(format!("{}/revocations.json", mock2.uri()));
    cfg2.revocation_publisher = "official".into();
    let manager2 = Arc::new(
        PluginManager::new(
            plugins.clone(),
            Arc::new(RwLock::new(cfg2)),
            Arc::new(AdapterManager::new()),
            Arc::new(EventBus::new()),
            false,
        )
        .await,
    );
    assert!(
        manager2.refresh_revocations().await.is_err(),
        "tampered list must be rejected"
    );
    let _ = std::fs::remove_dir_all(&home);
}

#[tokio::test]
async fn stale_revocation_list_blocks_install_by_mode() {
    use crate::plugin::signing::revocation::{RevocationList, RevocationRecord};
    use wiremock::matchers::{method as m_method, path as m_path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    // 过期列表（seq=1, expires 2000）
    let mock = MockServer::start().await;
    let (sk, vk) = generate_keypair();
    let pk = encode_public_key(&vk);
    let mut list = RevocationList {
        schema_version: 1,
        generated_at: "1999-01-01T00:00:00Z".into(),
        expires_at: "2000-01-01T00:00:00Z".into(),
        sequence_number: 1,
        records: vec![RevocationRecord {
            publisher: "other".into(),
            key_fingerprint: "fp".into(),
            revoked_at: "1999-01-01T00:00:00Z".into(),
            reason: "old".into(),
        }],
        signature: String::new(),
    };
    list.sign(&sk);
    Mock::given(m_method("GET"))
        .and(m_path("/revocations.json"))
        .respond_with(
            ResponseTemplate::new(200).set_body_string(serde_json::to_string(&list).unwrap()),
        )
        .mount(&mock)
        .await;

    // 构造一个合法的离线插件目录（签名用同一把受信任密钥）
    let home = temp_home("stale-revocations");
    let plugins = home.join("plugins");
    let dist = home.join("dist");
    std::fs::create_dir_all(&dist).unwrap();
    std::fs::write(
        dist.join("plugin.yaml"),
        "name: demo\nversion: 1.0.0\nsdk_version: 1\nauthor: official\ncommand: demo\n",
    )
    .unwrap();
    std::fs::write(dist.join("demo"), b"demo-binary").unwrap();
    let sig = PluginSignature {
        schema_version: SIGNATURE_SCHEMA_VERSION,
        name: "demo".into(),
        version: "1.0.0".into(),
        publisher: "official".into(),
        artifact: "demo".into(),
        signature: sign_artifact(b"demo-binary", &sk),
        public_key: pk.clone(),
    };
    sig.write_to(&dist.join("plugin.sig.json")).unwrap();

    let make_cfg = |allow_stale: bool| {
        let mut cfg = PluginConfig::default();
        cfg.trusted_publishers.insert("official".into(), pk.clone());
        cfg.revocation_list_url = Some(format!("{}/revocations.json", mock.uri()));
        cfg.revocation_publisher = "official".into();
        cfg.allow_stale_revocations = allow_stale;
        cfg
    };

    // 生产模式：本已过期 → 拒绝（即使 allowStaleRevocations=true 也不能绕过）
    for allow_stale in [false, true] {
        let mgr = Arc::new(
            PluginManager::new(
                plugins.clone(),
                Arc::new(RwLock::new(make_cfg(allow_stale))),
                Arc::new(AdapterManager::new()),
                Arc::new(EventBus::new()),
                true,
            )
            .await,
        );
        mgr.refresh_revocations().await.unwrap();
        assert!(mgr.revocation_status().stale);
        let err = mgr
            .install(InstallRequest {
                qualified: "demo".into(),
                file: Some(dist.clone()),
                ..Default::default()
            })
            .await
            .unwrap_err();
        assert!(
            matches!(err, PluginManagerError::StaleRevocationList),
            "production must refuse stale list: {err:?}"
        );
    }

    // 非生产 + allowStaleRevocations=true → 放行
    let mgr = Arc::new(
        PluginManager::new(
            plugins.clone(),
            Arc::new(RwLock::new(make_cfg(true))),
            Arc::new(AdapterManager::new()),
            Arc::new(EventBus::new()),
            false,
        )
        .await,
    );
    mgr.refresh_revocations().await.unwrap();
    let outcome = mgr
        .install(InstallRequest {
            qualified: "demo".into(),
            file: Some(dist.clone()),
            ..Default::default()
        })
        .await
        .expect("non-production + allowStaleRevocations=true allows stale list");
    assert_eq!(outcome.version, "1.0.0");

    let _ = std::fs::remove_dir_all(&home);
}

// ══════════════════════════════════════════════════════════════════
// 规则包签名（声明式规则包完整性 / 生产门禁）
// ══════════════════════════════════════════════════════════════════

fn write_rules_pack(base: &Path, name: &str, rule_text: &str) -> PathBuf {
    let pack = base.join(name);
    std::fs::create_dir_all(pack.join("rules")).unwrap();
    std::fs::write(
        pack.join("plugin.yaml"),
        format!("name: {name}\nversion: 1.0.0\nkind: rules\nsdk_version: 1\nauthor: pub-r\n"),
    )
    .unwrap();
    std::fs::write(pack.join("rules/x.yaml"), rule_text).unwrap();
    pack
}

const VALID_RULE: &str = "name: pack-signed\nversion: 1.0.0\nrulesSchemaVersion: 1\nmode: observe\nrules:\n  - id: r1\n    actions:\n      - type: log\n";

#[tokio::test]
async fn rules_pack_signature_verifies_trust_and_tamper() {
    let dir = temp_home("rules-sig");
    let manager = manager_with(
        dir.clone(),
        TestRegistry {
            catalog: PluginCatalog {
                schema_version: 1,
                plugins: vec![],
            },
            versions: vec![],
            artifact_bytes: vec![],
        },
    )
    .await;

    let src_root = dir.join("src-packs");
    std::fs::create_dir_all(&src_root).unwrap();
    let pack = write_rules_pack(&src_root, "pack-signed", VALID_RULE);
    let (sk, _vk) = generate_keypair();
    let sig = crate::plugin::signing::rulepack::sign_rules_pack(
        &pack,
        "pack-signed",
        "1.0.0",
        "pub-r",
        &sk,
    )
    .unwrap();
    sig.write_to(&pack.join("plugin.sig.json")).unwrap();

    // 未受信任发布者 + 未确认 → needs_trust（不落盘）
    let req = InstallRequest {
        qualified: "pack-signed".into(),
        file: Some(pack.clone()),
        ..Default::default()
    };
    let outcome = manager.install(req.clone()).await.expect("needs_trust");
    assert!(
        outcome.needs_trust,
        "signed untrusted rules pack must ask confirmation"
    );
    assert!(
        !dir.join("pack-signed").exists(),
        "must not install before confirm"
    );

    // 显式信任发布者后安装成功
    manager
        .trust_publisher("pub-r", &sig.public_key)
        .await
        .unwrap();
    let outcome = manager.install(req.clone()).await.expect("install signed");
    assert!(!outcome.needs_trust);
    assert_eq!(outcome.publisher, "pub-r");
    let installed = manager.list_installed().await;
    let p = installed
        .iter()
        .find(|p| p.name == "pack-signed")
        .expect("listed");
    assert_eq!(p.kind, "rules");
    assert_eq!(p.signature_valid, Some(true));

    // 篡改规则内容（仍合法 DSL）但保留原签名 → 摘要不匹配被拒
    std::fs::write(
        pack.join("rules/x.yaml"),
        VALID_RULE.replace("id: r1", "id: r2"),
    )
    .unwrap();
    let err = manager.install(req).await.unwrap_err();
    assert!(
        matches!(err, PluginManagerError::Signing(_)),
        "tampered pack must fail digest/signature verification: {err:?}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn rules_pack_unsigned_requires_allow_untrusted_in_production() {
    let dir = temp_home("rules-prod");
    let src = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/rules/rule-pack");
    let prod = Arc::new(
        PluginManager::new(
            dir.clone(),
            Arc::new(RwLock::new(PluginConfig::default())),
            Arc::new(AdapterManager::new()),
            Arc::new(EventBus::new()),
            true,
        )
        .await,
    );
    let err = prod
        .install(InstallRequest {
            qualified: "sensitive-words".into(),
            file: Some(src.clone()),
            ..Default::default()
        })
        .await
        .unwrap_err();
    assert!(
        matches!(err, PluginManagerError::SignatureRequired(_)),
        "production must require rule pack signature: {err:?}"
    );

    // allowUntrusted=true 显式放行（生产门禁豁免）
    let cfg = PluginConfig {
        allow_untrusted: true,
        ..Default::default()
    };
    let prod_allow = Arc::new(
        PluginManager::new(
            dir.clone(),
            Arc::new(RwLock::new(cfg)),
            Arc::new(AdapterManager::new()),
            Arc::new(EventBus::new()),
            true,
        )
        .await,
    );
    prod_allow
        .install(InstallRequest {
            qualified: "sensitive-words".into(),
            file: Some(src),
            ..Default::default()
        })
        .await
        .expect("allowUntrusted bypasses signature requirement");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn rule_plugin_example_installs_and_engine_discovers_relative_sources() {
    let dir = temp_home("rule-plugin-example");
    let manager = manager_with(
        dir.clone(),
        TestRegistry {
            catalog: PluginCatalog {
                schema_version: 1,
                plugins: vec![],
            },
            versions: vec![],
            artifact_bytes: vec![],
        },
    )
    .await;
    let src = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/rule-plugin");
    let outcome = manager
        .install(InstallRequest {
            qualified: "easybot-hello-rules".into(),
            file: Some(src),
            ..Default::default()
        })
        .await
        .expect("install rule example plugin");
    assert_eq!(outcome.name, "easybot-hello-rules");
    // 仓库自带示例插件已由 EasyIndie 发布者密钥签名（默认受信）：验签状态应为 valid
    let installed = manager.list_installed().await;
    let pack = installed
        .iter()
        .find(|p| p.name == "easybot-hello-rules")
        .expect("rule example listed");
    assert_eq!(pack.kind, "rules");
    assert_eq!(
        pack.signature_valid,
        Some(true),
        "example signature must verify"
    );
    assert_eq!(pack.publisher.as_deref(), Some("EasyIndie"));

    let engine = crate::rules::RulesEngine::new(dir.join("rules"));
    let info = engine.load_now();
    assert!(info.errors.is_empty(), "{:?}", info.errors);
    assert_eq!(info.packs.len(), 7, "example pack has 7 rule files");
    // source 必须是相对 plugins_dir 的路径（不应暴露宿主绝对路径）
    for pack in &info.packs {
        assert!(
            pack.source.starts_with("easybot-hello-rules/rules/"),
            "unexpected source: {}",
            pack.source
        );
    }
    // 三种模式都被加载
    let modes: std::collections::BTreeSet<&str> =
        info.packs.iter().map(|p| p.mode.as_str()).collect();
    assert!(modes.contains("guard") && modes.contains("transform") && modes.contains("observe"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn rules_pack_market_install_from_zip_meta_and_offline_zip() {
    use crate::plugin::registry::types::{PluginArtifact, RULES_ARTIFACT_KEY};
    let dir = temp_home("rules-market");
    let src = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/rules/rule-pack");
    let zip_bytes =
        crate::plugin::signing::rulepack::build_rules_pack_zip(&src).expect("zip rules pack");
    let sha = crate::updater::github::sha256_hex_bytes(&zip_bytes);
    let size = zip_bytes.len() as u64;

    let source = PluginSource {
        name: "sensitive-words".into(),
        publisher: "EasyIndie".into(),
        owner: "EasyIndie".into(),
        repo: "easybot-hello-rules".into(),
        display_name: Some("Sensitive Words".into()),
        description: None,
        tags: vec!["rules".into()],
        verified: true,
    };
    let meta = PluginVersionMeta {
        schema_version: 1,
        name: "sensitive-words".into(),
        version: "1.0.0".into(),
        sdk_version: 1,
        publisher: "EasyIndie".into(),
        tag: "v1.0.0".into(),
        channel: PluginChannel::Stable,
        requires: None,
        kind: Some("rules".into()),
        deprecated: false,
        changelog: Some("initial rule example".into()),
        artifacts: HashMap::from([(
            RULES_ARTIFACT_KEY.to_string(),
            PluginArtifact {
                url: "https://github.com/EasyIndie/easybot-hello-rules/releases/download/v1.0.0/sensitive-words-rules.zip".into(),
                size,
                sha256: sha.clone(),
                signature: None,
                public_key: None,
                library: Some("sensitive-words-rules.zip".into()),
            },
        )]),
    };
    let registry = TestRegistry {
        catalog: PluginCatalog {
            schema_version: 1,
            plugins: vec![source],
        },
        versions: vec![meta],
        artifact_bytes: zip_bytes.clone(),
    };
    let manager = manager_with(dir.clone(), registry).await;
    let outcome = manager
        .install(InstallRequest {
            qualified: "sensitive-words".into(),
            ..Default::default()
        })
        .await
        .expect("market install rules pack from zip");
    assert_eq!(outcome.name, "sensitive-words");
    assert!(outcome.platform.is_none());
    let installed = manager.list_installed().await;
    let pack = installed
        .iter()
        .find(|p| p.name == "sensitive-words")
        .expect("listed");
    assert_eq!(pack.kind, "rules");
    assert!(pack.enabled);
    let engine = crate::rules::RulesEngine::new(dir.join("rules"));
    let info = engine.load_now();
    assert!(info.packs.iter().any(|p| p.name == "sensitive-words"));

    // 离线 ZIP（install --file <rules.zip>）走同一流水线
    let dir2 = temp_home("rules-offline-zip");
    let zip_path = dir2.with_extension("rules.zip");
    std::fs::write(&zip_path, &zip_bytes).unwrap();
    let manager2 = manager_with(
        dir2.clone(),
        TestRegistry {
            catalog: PluginCatalog {
                schema_version: 1,
                plugins: vec![],
            },
            versions: vec![],
            artifact_bytes: vec![],
        },
    )
    .await;
    let outcome2 = manager2
        .install(InstallRequest {
            qualified: "sensitive-words".into(),
            file: Some(zip_path.clone()),
            ..Default::default()
        })
        .await
        .expect("offline rules zip install");
    assert_eq!(outcome2.name, "sensitive-words");
    let _ = std::fs::remove_file(&zip_path);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&dir2);
}
