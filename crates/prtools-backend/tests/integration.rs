//! L4 集成测试：`DesktopBackend` 的离线会话编排（临时 git 仓库 + FakeTransport +
//! MemoryStore；不联网、无真实 GitHub 写操作）。
//!
//! 语义对照：`prtools/app/desktop_backend.py`（只读）与
//! `prtools/tests/test_desktop_backend.py`；断言的错误码/文案逐字对齐 Python。
//!
//! 离线技术（本文件的核心搭建手法）：
//! - origin 保持假 GitHub URL（`https://github.com/test-owner/test-repo.git`）——
//!   `repository_from_remote` 只接受 github.com 形态（origin.rs），且 checkout
//!   身份指纹包含 origin URL，保持它稳定才能通过 `_check_checkout`；
//! - 真实 fetch/ls-remote 通过仓库本地配置 `url.<本地 bare>.insteadOf = <假 URL>`
//!   重写到本地 bare 仓库（整 URL 映射，避免前缀拼接的尾斜杠问题）——git 的
//!   insteadOf 是纯前缀替换，完整 URL 映射后 remainder 为空，结果即 bare 路径；
//! - GitHub API 全部经 `GitHubAPI::with_transport` + `testing::FakeTransport`
//!   注入（Python 测试 patch `_opener` 的等价物）；
//! - 凭据用 `credentials::MemoryStore`（经 SharedStore 包装保留 Arc 句柄）；
//!   偏好文件指向临时目录（`with_preferences_path`）。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use prtools_backend::{ApiFactory, DesktopBackend};
use prtools_github::testing::{http_status, json_ok, FakeTransport};
use prtools_github::{
    build_default_body, build_default_title, GitHubAPI, TransportFailure, TransportRequest,
    TransportSuccess,
};
use prtools_proto::ErrorCode;
use prtools_secure::credentials::{
    credential_read, credential_save, CredentialStorageError, CredentialStore, MemoryStore,
};
use serde_json::{json, Value};
use tempfile::TempDir;

/// 假 origin（checkout 身份稳定；真实 fetch 经 insteadOf 重写到本地 bare）。
const FAKE_ORIGIN: &str = "https://github.com/test-owner/test-repo.git";
const REPOSITORY: &str = "test-owner/test-repo";
const LOGIN: &str = "octo-user";
/// 合成 token（仅测试 fixture；绝不写入日志/断言消息之外的位置）。
const TOKEN: &str = "ghp_synthetic-token";

/// compare 测试用的固定 40-hex sha（各为 40 个相同 hex 字符）。
const SHA_MAIN: &str = "1111111111111111111111111111111111111111";
const SHA_FEATURE: &str = "2222222222222222222222222222222222222222";
const SHA_COMMIT: &str = "3333333333333333333333333333333333333333";

// ---------------------------------------------------------------------------
// 搭建辅助
// ---------------------------------------------------------------------------

/// 测试用 git 包装（与 gitops/tests/git_ops.rs 相同模式：离线、注入作者身份）。
fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .output()
        .expect("spawn git");
    assert!(
        out.status.success(),
        "git {:?} failed: {}\n{}",
        args,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// 只含一个提交 + 指定 origin 的工作仓库（describe/connect 用；不 fetch）。
fn plain_repo(origin: &str) -> (TempDir, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let work = root.path().join("work");
    git(
        root.path(),
        &["init", "--initial-branch=main", work.to_str().unwrap()],
    );
    fs::write(work.join("README.md"), "one\n").unwrap();
    git(&work, &["add", "-A"]);
    git(&work, &["commit", "-m", "first"]);
    git(&work, &["remote", "add", "origin", origin]);
    (root, work)
}

/// 生成假 git 包装脚本（方案 C，镜像 Python `SyntheticCheckoutTests` 的
/// `_fetch_output` 包装器，test_desktop_backend.py:1405-1412）：
/// - 子命令为 `fetch`/`ls-remote` 时，前置 `-c url.<本地bare file URI>.insteadOf=<假 origin>`
///   再转交真 git（per-command 注入，**不写进仓库配置**）；
/// - 其余子命令（get-url/rev-parse/for-each-ref/update-ref/config/ls-tree/…）
///   原样透传真 git。
///
/// 于是 `get-url origin` 仍返回假 GitHub URL（connect 的 `repository_from_remote`
/// 通过、checkout 身份稳定），而 fetch/ls-remote 被重定向到本地 bare（离线成功）。
/// 这化解了「持久 insteadOf 会改写 get-url」的矛盾——Python 用 `_fetch_output`
/// 包装器达到同一效果，Rust 用 `with_git_binary` 注入的包装脚本达到同一效果。
///
/// 受控偏离（环境相关）：Python 另设 `GIT_ALLOW_PROTOCOL=file` 禁网；但本机
/// git 2.53.0 上该变量会把 file 传输静默阻断（ls-remote/fetch 返回空），故此处
/// **不设**它。网络安全性由 insteadOf 全 URL 匹配（可靠重定向到 file://）+
/// 离线沙箱保证；若 insteadOf 失配，git 会尝试 github 并由离线环境快速失败。
fn write_fake_git(root: &Path, bare: &Path, origin: &str) -> PathBuf {
    let bare_uri = format!("file://{}", bare.display());
    let script = format!(
        "#!/bin/bash\nfor arg in \"$@\"; do\n  case \"$arg\" in\n    fetch|ls-remote)\n      exec git -c \"url.{bare_uri}.insteadOf={origin}\" \"$@\"\n      ;;\n  esac\ndone\nexec git \"$@\"\n"
    );
    let path = root.join("fakegit.sh");
    fs::write(&path, script).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    path
}

/// fetch/ls-remote 测试世界（方案 C）：真 bare + source + checkout 临时仓库；
/// checkout 的 origin=假 GitHub URL（配置里**无** insteadOf），fake git 包装脚本
/// 把 fetch/ls-remote 重定向到 bare。bare 含 4 个分支（main/feature/Beta/alpha）。
struct SyncWorld {
    root: TempDir,
    work: PathBuf,
    bare: PathBuf,
    fake_git: PathBuf,
}

fn sync_world() -> SyncWorld {
    let root = tempfile::tempdir().unwrap();
    let work = root.path().join("work");
    let bare = root.path().join("remote.git");
    git(
        root.path(),
        &["init", "-q", "--bare", "--initial-branch=main", bare.to_str().unwrap()],
    );
    git(
        root.path(),
        &["init", "-q", "--initial-branch=main", work.to_str().unwrap()],
    );
    fs::write(work.join("README.md"), "one\n").unwrap();
    git(&work, &["add", "-A"]);
    git(&work, &["commit", "-m", "first"]);
    // alpha @ first；再提交 second → main/feature/Beta @ second。
    // main 特意停在 "second"（README=two），给 fetch_remote_reports 测试的
    // 「克隆→写 three→commit→push 推进 main」留出变更空间（否则无 diff、commit 失败）。
    git(&work, &["branch", "alpha"]);
    fs::write(work.join("README.md"), "two\n").unwrap();
    git(&work, &["add", "-A"]);
    git(&work, &["commit", "-m", "second"]);
    git(&work, &["branch", "feature"]);
    git(&work, &["branch", "Beta"]);
    // 经本地路径 push 填 bare（不走 origin、不需 insteadOf；file 协议默认可用）。
    git(
        &work,
        &["push", "-q", bare.to_str().unwrap(), "main", "feature", "Beta", "alpha"],
    );
    // checkout 的 origin=假 GitHub URL（配置无 insteadOf → get-url 返回假 URL）。
    git(&work, &["remote", "add", "origin", FAKE_ORIGIN]);
    let fake_git = write_fake_git(root.path(), &bare, FAKE_ORIGIN);
    SyncWorld {
        root,
        work,
        bare,
        fake_git,
    }
}

/// 临时目录里的偏好文件路径（文件本身不存在；保存动作会创建）。
fn prefs_pair() -> (TempDir, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let pref_path = root.path().join(".preferences.json");
    (root, pref_path)
}

/// MemoryStore 的 Arc 共享包装（测试需要预填/回读同一存储）。
struct SharedStore(Arc<MemoryStore>);

impl CredentialStore for SharedStore {
    fn read(&self, repository: &str) -> Result<Option<String>, CredentialStorageError> {
        self.0.read(repository)
    }
    fn save(&self, repository: &str, token: &str) -> Result<(), CredentialStorageError> {
        self.0.save(repository, token)
    }
    fn delete(&self, repository: &str) -> Result<(), CredentialStorageError> {
        self.0.delete(repository)
    }
}

/// 注入 FakeTransport + MemoryStore + 临时偏好的后端（生产构造的凭据/偏好
/// 探测无副作用，随后全部被覆盖）。
fn test_backend(
    transport: Arc<FakeTransport>,
    store: Arc<MemoryStore>,
    prefs: PathBuf,
) -> DesktopBackend {
    let factory: ApiFactory = Arc::new(move |token: &str| {
        GitHubAPI::with_transport(token, "https://api.github.com", transport.clone())
    });
    DesktopBackend::new()
        .with_credentials(Box::new(SharedStore(store)))
        .with_api_factory(factory)
        .with_preferences_path(prefs)
}

/// API 路径（去掉注入 origin 前缀与查询串；FakeTransport 路由用）。
fn api_path(url: &str) -> &str {
    let path = url
        .strip_prefix("https://api.github.com")
        .unwrap_or(url);
    path.split('?').next().unwrap_or(path)
}

/// connect 流程的最小路由：/user → login；/repos/{repo} → 元数据。
fn connect_transport() -> Arc<FakeTransport> {
    FakeTransport::from_fn(route_connect)
}

fn route_connect(req: &TransportRequest) -> Result<TransportSuccess, TransportFailure> {
    match api_path(&req.url) {
        "/user" => json_ok(200, &json!({"login": LOGIN})),
        "/repos/test-owner/test-repo" => json_ok(200, &repository_metadata()),
        _ => Err(unexpected_endpoint()),
    }
}

fn repository_metadata() -> Value {
    json!({
        "private": true,
        "default_branch": "main",
        "permissions": {"admin": false, "maintain": false, "push": true, "pull": true},
    })
}

fn unexpected_endpoint() -> TransportFailure {
    TransportFailure::Unreachable(Box::new(std::io::Error::new(
        std::io::ErrorKind::UnexpectedEof,
        "unexpected endpoint",
    )))
}

/// compare 测试路由：connect 端点 + 404 之外的 branch tip + 固定 comparison。
fn compare_transport() -> Arc<FakeTransport> {
    FakeTransport::from_fn(|req| {
        match api_path(&req.url) {
            "/user" => json_ok(200, &json!({"login": LOGIN})),
            "/repos/test-owner/test-repo" => json_ok(200, &repository_metadata()),
            "/repos/test-owner/test-repo/branches/main" => branch_tip("main", SHA_MAIN),
            "/repos/test-owner/test-repo/branches/feature" => branch_tip("feature", SHA_FEATURE),
            "/repos/test-owner/test-repo/compare/main...feature" => {
                json_ok(200, &comparison_payload())
            }
            "/repos/test-owner/test-repo/compare/feature...main" => json_ok(200, &json!({
                "base_commit": {"sha": SHA_FEATURE}, "head_commit": {"sha": SHA_MAIN},
                "status": "behind", "ahead_by": 0, "behind_by": 1,
                "total_commits": 0, "commits": [], "files": []
            })),
            _ => Err(unexpected_endpoint()),
        }
    })
}

fn branch_tip(name: &str, sha: &str) -> Result<TransportSuccess, TransportFailure> {
    json_ok(200, &json!({"name": name, "commit": {"sha": sha}}))
}

/// 固定 comparison：1 commit / 1 file；patch 与 additions/deletions/changes
/// 严格一致（`patch_is_complete` 的保守核对才会判 available → complete=true）。
fn comparison_payload() -> Value {
    json!({
        "base_commit": {"sha": SHA_MAIN},
        "head_commit": {"sha": SHA_FEATURE},
        "total_commits": 1,
        "status": "ahead",
        "ahead_by": 1,
        "behind_by": 0,
        "commits": [{"sha": SHA_COMMIT, "commit": {"message": "feat: add feature\n\nDetails"}}],
        "files": [{
            "filename": "src/lib.rs",
            "status": "added",
            "additions": 3,
            "deletions": 0,
            "changes": 3,
            "patch": "@@ -0,0 +1,3 @@\n+one\n+two\n+three\n",
        }],
    })
}

/// 手动 token 连接（多数测试的前置）。
fn connect(backend: &mut DesktopBackend, path: &Path) -> Value {
    backend
        .connect_repository(path.to_str().unwrap(), Some(json!(TOKEN)), None, false)
        .expect("connect with manual token")
}

// ---------------------------------------------------------------------------
// 1. describe_repository（desktop_backend.py:365-376）
// ---------------------------------------------------------------------------

#[test]
fn describe_missing_folder_is_git_repository_invalid() {
    let backend = DesktopBackend::new();
    let error = backend
        .describe_repository("/definitely/not/here/synthetic")
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::GitRepositoryInvalid);
    // desktop_backend.py:369
    assert_eq!(error.message, "The selected folder is not available.");
}

#[test]
fn describe_plain_file_asks_for_folder() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("plain.txt");
    fs::write(&file, "x").unwrap();
    let backend = DesktopBackend::new();
    let error = backend.describe_repository(file.to_str().unwrap()).unwrap_err();
    assert_eq!(error.code, ErrorCode::GitRepositoryInvalid);
    // desktop_backend.py:371（路径存在但不是目录）
    assert_eq!(error.message, "Select a local Git repository folder.");
}

#[test]
fn describe_directory_without_git_maps_to_default_message() {
    let root = tempfile::tempdir().unwrap();
    let plain = root.path().join("plain");
    fs::create_dir(&plain).unwrap();
    let backend = DesktopBackend::new();
    let error = backend
        .describe_repository(plain.to_str().unwrap())
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::GitRepositoryInvalid);
    // rev-parse 失败 → GitRunner::output 默认文案（desktop_backend.py:214 同文案）
    assert_eq!(
        error.message,
        "The selected folder is not a usable Git repository."
    );
}

#[test]
fn describe_repository_without_origin_is_invalid() {
    let root = tempfile::tempdir().unwrap();
    let work = root.path().join("work");
    git(
        root.path(),
        &["init", "--initial-branch=main", work.to_str().unwrap()],
    );
    // 无 origin：`remote get-url origin` 失败 → git_repository_invalid 默认文案。
    let backend = DesktopBackend::new();
    let error = backend.describe_repository(work.to_str().unwrap()).unwrap_err();
    assert_eq!(error.code, ErrorCode::GitRepositoryInvalid);
    assert_eq!(
        error.message,
        "The selected folder is not a usable Git repository."
    );
}

#[test]
fn describe_local_path_origin_is_unsupported_remote() {
    let root = tempfile::tempdir().unwrap();
    let bare = root.path().join("local.git");
    git(root.path(), &["init", "--bare", bare.to_str().unwrap()]);
    let work = root.path().join("work");
    git(
        root.path(),
        &["init", "--initial-branch=main", work.to_str().unwrap()],
    );
    git(&work, &["remote", "add", "origin", bare.to_str().unwrap()]);
    let backend = DesktopBackend::new();
    let error = backend.describe_repository(work.to_str().unwrap()).unwrap_err();
    // 本地路径 origin 非 GitHub 形态（desktop_backend.py:166-176 同语义）。
    assert_eq!(error.code, ErrorCode::UnsupportedRemote);
    assert_eq!(
        error.message,
        "Select a repository whose origin is a GitHub.com HTTPS or SSH remote."
    );
}

#[test]
fn describe_repository_returns_metadata_with_redacted_origin() {
    let (_root, work) = plain_repo(FAKE_ORIGIN);
    let backend = DesktopBackend::new();
    let value = backend.describe_repository(work.to_str().unwrap()).unwrap();
    assert_eq!(value["repository"], REPOSITORY);
    let canonical = fs::canonicalize(&work).unwrap();
    assert_eq!(value["root"].as_str().unwrap(), canonical.to_str().unwrap());
    // 无凭据样内容的 origin 原样返回（redact 不改变）；响应不含 token 字段。
    assert_eq!(value["origin_url"], FAKE_ORIGIN);
    assert!(value.get("token").is_none());
    let keys: Vec<&str> = value.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys.len(), 3, "describe 响应恰为 3 键: {keys:?}");
}

// ---------------------------------------------------------------------------
// 2. connect_repository（desktop_backend.py:398-494）
// ---------------------------------------------------------------------------

#[test]
fn connect_rejects_invalid_tokens() {
    let (_root, work) = plain_repo(FAKE_ORIGIN);
    let (_prefs_root, prefs) = prefs_pair();
    let mut backend = test_backend(connect_transport(), Arc::new(MemoryStore::new()), prefs);
    // 含空格（非 [!-~]）
    let error = backend
        .connect_repository(work.to_str().unwrap(), Some(json!("has space")), None, false)
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::CredentialInvalid);
    // desktop_backend.py:424
    assert_eq!(error.message, "Enter a valid GitHub token.");
    // 空串
    let error = backend
        .connect_repository(work.to_str().unwrap(), Some(json!("")), None, false)
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::CredentialInvalid);
    // 非字符串（数字）：worker 透传原始 Value，backend 门槛拒绝
    let error = backend
        .connect_repository(work.to_str().unwrap(), Some(json!(123)), None, false)
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::CredentialInvalid);
    // 失败后不留下活跃会话
    let error = backend.load_branches().unwrap_err();
    assert_eq!(error.code, ErrorCode::GithubAuthRequired);
}

#[test]
fn connect_manual_token_success() {
    let (_root, work) = plain_repo(FAKE_ORIGIN);
    let (_prefs_root, prefs) = prefs_pair();
    let transport = connect_transport();
    let mut backend = test_backend(transport.clone(), Arc::new(MemoryStore::new()), prefs);
    let info = connect(&mut backend, &work);
    assert_eq!(info["repository"], REPOSITORY);
    assert_eq!(info["login"], LOGIN);
    assert_eq!(info["private"], true);
    assert_eq!(info["default_branch"], "main");
    assert_eq!(info["permissions"]["push"], true);
    assert_eq!(info["current_branch"], "main");
    assert_eq!(info["origin_url"], FAKE_ORIGIN);
    // SAFE-03：token 只出现在请求头，绝不在响应。
    let text = info.to_string();
    assert!(!text.contains(TOKEN), "token 不得出现在响应: {text}");
    // 请求序列：/user（身份）→ /repos/{repo}（元数据），均带 Bearer 头。
    let recorded = transport.recorded();
    assert_eq!(recorded.len(), 2);
    assert_eq!(recorded[0].url, "https://api.github.com/user");
    assert_eq!(
        recorded[1].url,
        "https://api.github.com/repos/test-owner/test-repo"
    );
    let auth: String = recorded[0]
        .headers
        .iter()
        .find(|(name, _)| name == "Authorization")
        .map(|(_, value)| value.clone())
        .expect("authorization header");
    assert_eq!(auth, format!("Bearer {TOKEN}"));
}

#[test]
fn connect_expected_repository_mismatch() {
    let (_root, work) = plain_repo(FAKE_ORIGIN);
    let (_prefs_root, prefs) = prefs_pair();
    let mut backend = test_backend(connect_transport(), Arc::new(MemoryStore::new()), prefs);
    let error = backend
        .connect_repository(
            work.to_str().unwrap(),
            Some(json!(TOKEN)),
            Some("other/repo"),
            false,
        )
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::RepositoryChanged);
    // desktop_backend.py:410
    assert_eq!(
        error.message,
        "Repository origin changed; reconnect before using the saved token."
    );
    // 大小写不敏感匹配 → 成功（casefold 等价，受控差异 6）。
    let info = backend
        .connect_repository(
            work.to_str().unwrap(),
            Some(json!(TOKEN)),
            Some("TEST-OWNER/TEST-REPO"),
            false,
        )
        .unwrap();
    assert_eq!(info["login"], LOGIN);
}

#[test]
fn connect_api_401_maps_to_manual_rejection() {
    let (_root, work) = plain_repo(FAKE_ORIGIN);
    let (_prefs_root, prefs) = prefs_pair();
    let transport = FakeTransport::from_fn(|req| {
        if api_path(&req.url) == "/user" {
            http_status(401, vec![])
        } else {
            route_connect(req)
        }
    });
    let mut backend = test_backend(transport, Arc::new(MemoryStore::new()), prefs);
    let error = backend
        .connect_repository(work.to_str().unwrap(), Some(json!(TOKEN)), None, false)
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::GithubAuthFailed);
    // _connect_credential_error（desktop_backend.py:385-396，manual 来源文案）
    assert_eq!(
        error.message,
        "GitHub rejected this PAT. Check whether it is valid, expired or revoked."
    );
    // 被拒凭据不留下活跃会话：后续在线动作 → github_auth_required。
    let error = backend.load_branches().unwrap_err();
    assert_eq!(error.code, ErrorCode::GithubAuthRequired);
    assert_eq!(error.message, "Connect a local GitHub repository first.");
}

#[test]
fn connect_api_403_maps_to_access_denied() {
    let (_root, work) = plain_repo(FAKE_ORIGIN);
    let (_prefs_root, prefs) = prefs_pair();
    let transport = FakeTransport::from_fn(|req| {
        match api_path(&req.url) {
            "/user" => json_ok(200, &json!({"login": LOGIN})),
            "/repos/test-owner/test-repo" => http_status(403, vec![]),
            _ => route_connect(req),
        }
    });
    let mut backend = test_backend(transport, Arc::new(MemoryStore::new()), prefs);
    let error = backend
        .connect_repository(work.to_str().unwrap(), Some(json!(TOKEN)), None, false)
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::GithubAccessDenied);
    // _connect_credential_error（desktop_backend.py:390-393）
    assert_eq!(
        error.message,
        "This credential cannot access the selected repository through the GitHub API. Check this repository in the PAT's selection or organization approval."
    );
}

#[test]
fn connect_auto_saved_uses_platform_store() {
    let (_root, work) = plain_repo(FAKE_ORIGIN);
    let (_prefs_root, prefs) = prefs_pair();
    let store = Arc::new(MemoryStore::new());
    credential_save(&*store, REPOSITORY, TOKEN).unwrap();
    let mut backend = test_backend(connect_transport(), store, prefs);
    // auto_saved=true 且未提供 token → 读平台存储（MemoryStore）。
    let info = backend
        .connect_repository(work.to_str().unwrap(), None, None, true)
        .unwrap();
    assert_eq!(info["login"], LOGIN);
    assert!(info.get("credential_read_warning").is_none());
    // supplied 在 auto_saved 读取之后判定（desktop_backend.py:421-425）：
    // 存储读出的 token 同样记为 manual → 保存动作可用（幂等覆盖）。
    let saved = backend.save_repository_credential().unwrap();
    assert_eq!(saved, json!({"saved": true}));
    // 对照：token 缺失（无存储、无会话）时保存被拒的文案见
    // release_keeps_session_credential_sign_out_clears_it。
}

#[test]
fn connect_saved_repository_roundtrip() {
    let (_root, work) = plain_repo(FAKE_ORIGIN);
    let (_prefs_root, prefs) = prefs_pair();
    let store = Arc::new(MemoryStore::new());
    credential_save(&*store, REPOSITORY, TOKEN).unwrap();
    let mut backend = test_backend(connect_transport(), store, prefs.clone());
    let info = backend
        .connect_saved_repository(work.to_str().unwrap(), None)
        .unwrap()
        .expect("saved token connects");
    assert_eq!(info["login"], LOGIN);
    assert_eq!(info["repository"], REPOSITORY);
    // expected 不匹配 → repository_changed（desktop_backend.py:512）。
    let error = backend
        .connect_saved_repository(work.to_str().unwrap(), Some("other/repo"))
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::RepositoryChanged);
    assert_eq!(
        error.message,
        "Repository origin changed; reconnect before using the saved token."
    );
    // 空存储 → Ok(None)（worker 层收敛为 data:null）。
    let (_root2, work2) = plain_repo(FAKE_ORIGIN);
    let (_prefs_root2, prefs2) = prefs_pair();
    let mut empty = test_backend(connect_transport(), Arc::new(MemoryStore::new()), prefs2);
    assert!(empty
        .connect_saved_repository(work2.to_str().unwrap(), None)
        .unwrap()
        .is_none());
}

#[test]
fn save_repository_credential_stores_manual_token() {
    let (_root, work) = plain_repo(FAKE_ORIGIN);
    let (_prefs_root, prefs) = prefs_pair();
    let store = Arc::new(MemoryStore::new());
    let mut backend = test_backend(connect_transport(), store.clone(), prefs);
    connect(&mut backend, &work);
    let saved = backend.save_repository_credential().unwrap();
    assert_eq!(saved, json!({"saved": true}));
    // 存储命中（仓库身份大小写不敏感；MemoryStore 内部 casefold target）。
    let stored = credential_read(&*store, REPOSITORY).unwrap();
    assert_eq!(stored.as_deref(), Some(TOKEN));
    let stored = credential_read(&*store, "Test-Owner/Test-Repo").unwrap();
    assert_eq!(stored.as_deref(), Some(TOKEN));
}

// ---------------------------------------------------------------------------
// 3. load_branches（desktop_backend.py:719-738）
// ---------------------------------------------------------------------------

#[test]
fn load_branches_unconnected_requires_auth() {
    let mut backend = DesktopBackend::new();
    let error = backend.load_branches().unwrap_err();
    // observe → check_checkout（desktop_backend.py:567）
    assert_eq!(error.code, ErrorCode::GithubAuthRequired);
    assert_eq!(error.message, "Connect a local GitHub repository first.");
}

#[test]
fn load_branches_reads_local_tracking_refs() {
    let (_root, work) = plain_repo(FAKE_ORIGIN);
    let sha = git(&work, &["rev-parse", "HEAD"]);
    // 直接建 tracking refs（纯本地读取路径，无需 fetch）。
    git(&work, &["update-ref", "refs/remotes/origin/main", &sha]);
    git(&work, &["update-ref", "refs/remotes/origin/feature", &sha]);
    let (_prefs_root, prefs) = prefs_pair();
    let mut backend = test_backend(connect_transport(), Arc::new(MemoryStore::new()), prefs);
    connect(&mut backend, &work);
    let value = backend.load_branches().unwrap();
    let branches = value["branches"].as_array().unwrap();
    assert_eq!(branches.len(), 2);
    // (casefold, name) 排序：feature < main
    assert_eq!(branches[0]["name"], "feature");
    assert_eq!(branches[0]["sha"], sha);
    assert_eq!(branches[1]["name"], "main");
    assert_eq!(value["cache_state"], "readable");
    // 加载后 workflow_files 键存在（无 workflows 目录 → 空列表）。
    assert_eq!(value["workflow_files"], json!([]));
}

// ---------------------------------------------------------------------------
// 4. fetch_remote（desktop_backend.py:1076-1126）
// ---------------------------------------------------------------------------

#[test]
fn fetch_remote_reports_added_and_updated() {
    let world = sync_world();
    let (_prefs_root, prefs) = prefs_pair();
    let mut backend =
        test_backend(connect_transport(), Arc::new(MemoryStore::new()), prefs)
            .with_git_binary(world.fake_git.to_str().unwrap());
    connect(&mut backend, &world.work);
    // 首次 fetch：4 个远端分支全部为新增（tracking refs 已在搭建时清空）。
    let result = backend.fetch_remote(false).unwrap();
    assert_eq!(result["count"], 4);
    assert_eq!(result["added"], 4);
    assert_eq!(result["updated"], 0);
    assert_eq!(result["tags_fresh"], false);
    assert!(result.get("tags_count").is_none());
    assert_eq!(result["workflow_files"], json!([]));
    let names: Vec<&str> = result["branches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["name"].as_str().unwrap())
        .collect();
    // casefold 排序：alpha < Beta < feature < main（ASCII 排序 Beta 会在最前）。
    assert_eq!(names, ["alpha", "Beta", "feature", "main"]);
    // 再次 fetch：无变化。
    let again = backend.fetch_remote(false).unwrap();
    assert_eq!(again["count"], 4);
    assert_eq!(again["added"], 0);
    assert_eq!(again["updated"], 0);
    // 远端 main 前进一个提交 → updated=1。
    let clone = world.root.path().join("clone");
    git(
        world.root.path(),
        &["clone", world.bare.to_str().unwrap(), clone.to_str().unwrap()],
    );
    fs::write(clone.join("README.md"), "three\n").unwrap();
    git(&clone, &["add", "-A"]);
    git(&clone, &["commit", "-m", "third"]);
    git(&clone, &["push", "origin", "main"]);
    let moved = backend.fetch_remote(false).unwrap();
    assert_eq!(moved["count"], 4);
    assert_eq!(moved["added"], 0);
    assert_eq!(moved["updated"], 1);
}

#[test]
fn fetch_remote_failure_freezes_display() {
    let world = sync_world();
    let (_prefs_root, prefs) = prefs_pair();
    let mut backend =
        test_backend(connect_transport(), Arc::new(MemoryStore::new()), prefs)
            .with_git_binary(world.fake_git.to_str().unwrap());
    connect(&mut backend, &world.work);
    // 先成功一次 → branch_display 持有 4 个分支。
    backend.fetch_remote(false).unwrap();
    // 破坏：删除 bare 仓库。fake git 包装器仍把 fetch 重定向到该 file:// 路径，
    // git fetch 因「仓库不存在」快速失败（GIT_ALLOW_PROTOCOL=file，无网络回退）
    // → 精确落入 git_fetch_failed；origin URL 不变 → checkout 身份稳定
    // （不会误报 repository_changed）。
    fs::remove_dir_all(&world.bare).unwrap();
    let error = backend.fetch_remote(false).unwrap_err();
    assert_eq!(error.code, ErrorCode::GitFetchFailed);
    // desktop_backend.py:1094-1096 固定文案
    assert_eq!(
        error.message,
        "Git could not safely synchronize origin refs. Check origin access and ref conflicts, then retry."
    );
    // freeze 行为：load_branches 返回上一次成功快照而非报错。
    let frozen = backend.load_branches().unwrap();
    let names: Vec<&str> = frozen["branches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["alpha", "Beta", "feature", "main"]);
    assert_eq!(frozen["cache_state"], "readable");
}

// ---------------------------------------------------------------------------
// 5. list_origin_branches（desktop_backend.py:1371-1383）
// ---------------------------------------------------------------------------

#[test]
fn list_origin_branches_sorted_casefold() {
    let world = sync_world();
    let (_prefs_root, prefs) = prefs_pair();
    let mut backend =
        test_backend(connect_transport(), Arc::new(MemoryStore::new()), prefs)
            .with_git_binary(world.fake_git.to_str().unwrap());
    // 未连接 → github_auth_required（check_checkout）。
    let error = backend.list_origin_branches().unwrap_err();
    assert_eq!(error.code, ErrorCode::GithubAuthRequired);
    assert_eq!(error.message, "Connect a local GitHub repository first.");
    connect(&mut backend, &world.work);
    let value = backend.list_origin_branches().unwrap();
    // ls-remote 走本地 origin（insteadOf）；(casefold, name) 排序。
    assert_eq!(
        value["origin_branches"],
        json!(["alpha", "Beta", "feature", "main"])
    );
    assert_eq!(value["branches_fresh"], false);
    assert_eq!(value["origin_branch_count"], 4);
    assert_eq!(value["cache_hit"], false);
    // fetch 之后 branches_fresh=true。
    backend.fetch_remote(false).unwrap();
    let value = backend.list_origin_branches().unwrap();
    assert_eq!(value["branches_fresh"], true);
    assert_eq!(
        value["origin_branches"],
        json!(["alpha", "Beta", "feature", "main"])
    );
}

// ---------------------------------------------------------------------------
// 6. compare（desktop_backend.py:1950-1991；默认标题/正文 github_api.py:116-152）
// ---------------------------------------------------------------------------

#[test]
fn compare_online_only_with_default_title_body() {
    let world = sync_world();
    let (_prefs_root, prefs) = prefs_pair();
    let mut backend =
        test_backend(compare_transport(), Arc::new(MemoryStore::new()), prefs)
            .with_git_binary(world.fake_git.to_str().unwrap());
    connect(&mut backend, &world.work);
    // 未 fetch → online_only；names 来自 online_heads（list_origin_branches 填充）。
    backend.list_origin_branches().unwrap();
    let result = backend.compare(Some("main"), Some("feature")).unwrap();
    assert_eq!(result["online_only"], true);
    assert_eq!(result["repository"], REPOSITORY);
    assert_eq!(result["base"], "main");
    assert_eq!(result["source"], "feature");
    assert_eq!(result["status"], "ahead");
    assert_eq!(result["ahead_by"], 1);
    assert_eq!(result["behind_by"], 0);
    assert_eq!(result["complete"], true);
    assert_eq!(result["truncated"], false);
    assert_eq!(result["files_complete"], true);
    assert_eq!(result["commits_complete"], true);
    assert_eq!(result["base_sha"], SHA_MAIN);
    assert_eq!(result["source_sha"], SHA_FEATURE);
    // default_title/default_body 与 prtools_github::build_default_* 语义一致
    //（用结果自身的 commits/files/sha 作输入——与 backend 调用点相同）。
    let commits = result["commits"].as_array().unwrap();
    let files = result["files"].as_array().unwrap();
    assert_eq!(commits.len(), 1);
    assert_eq!(
        result["default_title"],
        json!(build_default_title(commits, "main", "feature"))
    );
    let base_sha = result["base_sha"].as_str().unwrap();
    let source_sha = result["source_sha"].as_str().unwrap();
    assert_eq!(
        result["default_body"],
        json!(build_default_body(
            commits, files, "main", "feature", base_sha, source_sha, false
        ))
    );
    // 抽查（不只依赖自一致）：首主题、文件行、sha 缩写行。
    assert_eq!(result["default_title"], "feat: add feature");
    let body = result["default_body"].as_str().unwrap();
    assert!(body.contains("- feat: add feature"), "{body}");
    assert!(body.contains("- src/lib.rs (added) +3/-0"), "{body}");
    assert!(body.contains("`1111111...2222222`."), "{body}");
    assert!(!body.contains("truncated"), "{body}");
}

#[test]
fn swapping_an_empty_comparison_requests_the_other_direction() {
    let world = sync_world();
    let (_prefs_root, prefs) = prefs_pair();
    let transport = compare_transport();
    let mut backend = test_backend(transport.clone(), Arc::new(MemoryStore::new()), prefs)
        .with_git_binary(world.fake_git.to_str().unwrap());
    connect(&mut backend, &world.work);
    backend.list_origin_branches().unwrap();
    let empty = backend.compare(Some("feature"), Some("main")).unwrap();
    assert_eq!(empty["files"], json!([]));
    assert_eq!(empty["behind_by"], 1);
    let swapped = backend.compare(Some("main"), Some("feature")).unwrap();
    assert_eq!(swapped["files"][0]["patch"], "@@ -0,0 +1,3 @@\n+one\n+two\n+three\n");
    let requests = transport.recorded();
    let paths: Vec<_> = requests.iter().map(|req| api_path(&req.url))
        .filter(|path| path.contains("/compare/")).collect();
    assert_eq!(paths, [
        "/repos/test-owner/test-repo/compare/feature...main",
        "/repos/test-owner/test-repo/compare/main...feature",
    ]);
}

#[test]
fn compare_rejects_unknown_or_equal_branches() {
    let world = sync_world();
    let (_prefs_root, prefs) = prefs_pair();
    let mut backend =
        test_backend(compare_transport(), Arc::new(MemoryStore::new()), prefs)
            .with_git_binary(world.fake_git.to_str().unwrap());
    // 未连接：names 为空 → branch_unverified（api 调用之前的门槛）。
    let error = backend.compare(Some("main"), Some("feature")).unwrap_err();
    assert_eq!(error.code, ErrorCode::BranchUnverified);
    assert_eq!(
        error.message,
        "Choose both branches from the current remote branch list."
    );
    connect(&mut backend, &world.work);
    backend.list_origin_branches().unwrap();
    // 列表外分支 → branch_unverified。
    let error = backend.compare(Some("main"), Some("nope")).unwrap_err();
    assert_eq!(error.code, ErrorCode::BranchUnverified);
    assert_eq!(
        error.message,
        "Choose both branches from the current remote branch list."
    );
    // base == source → invalid_branch。
    let error = backend.compare(Some("main"), Some("main")).unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidBranch);
    assert_eq!(error.message, "Base and source branches must be different.");
    // 双缺失 → branch_unverified（空串不在列表）。
    let error = backend.compare(None, None).unwrap_err();
    assert_eq!(error.code, ErrorCode::BranchUnverified);
}

// ---------------------------------------------------------------------------
// 7. settings（desktop_backend.py:2019-2115）
// ---------------------------------------------------------------------------

#[test]
fn load_settings_missing_file_returns_defaults() {
    let (_prefs_root, prefs) = prefs_pair();
    let backend = test_backend(connect_transport(), Arc::new(MemoryStore::new()), prefs);
    let value = backend.load_settings().unwrap();
    // 偏好文件缺失 → github_app_unconfigured → 缺省形态（desktop_backend.py:2019-2034）。
    assert_eq!(
        value,
        json!({
            "draft": {},
            "branch_selection": null,
            "reviewer_selection": null,
            "tag_rules": {},
        })
    );
}

#[test]
fn remember_local_repository_path_roundtrip() {
    let (_prefs_root, prefs) = prefs_pair();
    let mut backend = test_backend(connect_transport(), Arc::new(MemoryStore::new()), prefs);
    let saved = backend
        .remember_local_repository_path("/synthetic/repos/demo")
        .unwrap();
    assert_eq!(saved, json!({"saved": true}));
    let loaded = backend.load_settings().unwrap();
    assert_eq!(
        loaded["draft"]["local_repository_path"],
        "/synthetic/repos/demo"
    );
    // 空白路径 → preferences_invalid（desktop_backend.py:2097）。
    let error = backend.remember_local_repository_path("   ").unwrap_err();
    assert_eq!(error.code, ErrorCode::PreferencesInvalid);
    assert_eq!(
        error.message,
        "The selected local directory path is invalid."
    );
}

#[test]
fn save_settings_validation_errors() {
    let (_prefs_root, prefs) = prefs_pair();
    let mut backend = test_backend(connect_transport(), Arc::new(MemoryStore::new()), prefs);
    // draft 缺失 / 非对象（desktop_backend.py:2058）
    let error = backend.save_settings(None).unwrap_err();
    assert_eq!(error.code, ErrorCode::PreferencesInvalid);
    assert_eq!(error.message, "The saved PR settings are invalid.");
    let error = backend.save_settings(Some(&json!("string"))).unwrap_err();
    assert_eq!(error.code, ErrorCode::PreferencesInvalid);
    assert_eq!(error.message, "The saved PR settings are invalid.");
    // 不支持的字段（desktop_backend.py:2062）
    let error = backend.save_settings(Some(&json!({"nope": 1}))).unwrap_err();
    assert_eq!(error.code, ErrorCode::PreferencesInvalid);
    assert_eq!(
        error.message,
        "The saved PR settings contain unsupported fields."
    );
    // 文本字段类型非法（desktop_backend.py:2071）
    let error = backend
        .save_settings(Some(&json!({"repository": REPOSITORY, "title": 5})))
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::PreferencesInvalid);
    assert_eq!(
        error.message,
        "The saved PR settings contain invalid values."
    );
    // reviewers 非数组（desktop_backend.py:2071）
    let error = backend
        .save_settings(Some(&json!({"repository": REPOSITORY, "reviewers": "x"})))
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::PreferencesInvalid);
    assert_eq!(
        error.message,
        "The saved PR settings contain invalid values."
    );
    // secret 样内容（desktop_backend.py:2073；键值模式 password=…）
    let error = backend
        .save_settings(Some(&json!({"repository": REPOSITORY, "title": "password=hunter2"})))
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::ContentContainsSecret);
    assert_eq!(
        error.message,
        "Remove credential-like content before saving the draft."
    );
    // 未连接 → repository_unverified（desktop_backend.py:2077）
    let error = backend
        .save_settings(Some(&json!({"repository": REPOSITORY, "title": "t"})))
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::RepositoryUnverified);
    assert_eq!(
        error.message,
        "Connect the draft's repository before saving its reviewers."
    );
}

#[test]
fn save_settings_success_when_connected() {
    let (_root, work) = plain_repo(FAKE_ORIGIN);
    let (_prefs_root, prefs) = prefs_pair();
    let mut backend = test_backend(connect_transport(), Arc::new(MemoryStore::new()), prefs);
    connect(&mut backend, &work);
    let saved = backend
        .save_settings(Some(&json!({
            "repository": REPOSITORY,
            "base_branch": "main",
            "source_branch": "feature",
            "title": "My pull request",
            "body": "Details",
            "reviewers": ["octo-user"],
        })))
        .unwrap();
    assert_eq!(saved["draft"]["title"], "My pull request");
    assert_eq!(saved["reviewer_selection"]["repository"], REPOSITORY);
    assert_eq!(saved["reviewer_selection"]["reviewers"], json!(["octo-user"]));
    // 仓库一致性为 casefold 匹配（desktop_backend.py:2075-2077）。
    let saved2 = backend
        .save_settings(Some(&json!({"repository": "TEST-OWNER/TEST-REPO", "title": "t"})))
        .unwrap();
    assert_eq!(saved2["reviewer_selection"]["repository"], REPOSITORY);
    assert_eq!(saved2["reviewer_selection"]["reviewers"], json!([]));
    // load_settings 读回。
    let loaded = backend.load_settings().unwrap();
    assert_eq!(loaded["draft"]["title"], "t");
    assert_eq!(loaded["branch_selection"], json!(null));
}

#[test]
fn remember_branch_selection_requires_fetch_then_saves() {
    let world = sync_world();
    let (_prefs_root, prefs) = prefs_pair();
    let mut backend =
        test_backend(connect_transport(), Arc::new(MemoryStore::new()), prefs)
            .with_git_binary(world.fake_git.to_str().unwrap());
    // 未连接 → fetch_required（repository 为空短路，desktop_backend.py:2038）
    let error = backend
        .remember_branch_selection(Some("main"), Some("feature"))
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::FetchRequired);
    assert_eq!(
        error.message,
        "Fetch the selected repository before saving its branches."
    );
    connect(&mut backend, &world.work);
    // 已连接未 fetch → fetch_required。
    let error = backend
        .remember_branch_selection(Some("main"), None)
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::FetchRequired);
    backend.fetch_remote(false).unwrap();
    // 不在已 fetch 列表 → branch_unverified（desktop_backend.py:2043）
    let error = backend
        .remember_branch_selection(Some("nope"), None)
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::BranchUnverified);
    assert_eq!(
        error.message,
        "Choose branches from the fetched origin refs."
    );
    // 缺失分支 → branch_unverified。
    let error = backend
        .remember_branch_selection(None, None)
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::BranchUnverified);
    // 合法 → 保存；load_settings 读回。
    let saved = backend
        .remember_branch_selection(Some("main"), Some("feature"))
        .unwrap();
    assert_eq!(saved, json!({"saved": true}));
    let loaded = backend.load_settings().unwrap();
    assert_eq!(
        loaded["branch_selection"],
        json!({
            "repository": REPOSITORY,
            "base_branch": "main",
            "source_branch": "feature",
        })
    );
}

// ---------------------------------------------------------------------------
// 8. release_repository / sign_out（desktop_backend.py:348-364）
// ---------------------------------------------------------------------------

#[test]
fn release_keeps_session_credential_sign_out_clears_it() {
    let (_root, work) = plain_repo(FAKE_ORIGIN);
    let (_prefs_root, prefs) = prefs_pair();
    let mut backend = test_backend(connect_transport(), Arc::new(MemoryStore::new()), prefs);
    connect(&mut backend, &work);
    // release：保留会话凭据 → 无 token 重连复用会话（仅 /repos 元数据请求）。
    backend.release_repository();
    let error = backend.load_branches().unwrap_err();
    assert_eq!(error.code, ErrorCode::GithubAuthRequired);
    assert_eq!(error.message, "Connect a local GitHub repository first.");
    let info = backend
        .connect_repository(work.to_str().unwrap(), None, None, false)
        .unwrap();
    assert_eq!(info["login"], LOGIN);
    // release 后无 manual token → 保存凭据被拒。
    backend.release_repository();
    let error = backend.save_repository_credential().unwrap_err();
    assert_eq!(error.code, ErrorCode::GithubAuthRequired);
    assert_eq!(error.message, "Verify a repository token before saving it.");
    // sign_out：清空会话凭据 → 在线动作全部 github_auth_required。
    backend.sign_out();
    let error = backend.load_branches().unwrap_err();
    assert_eq!(error.code, ErrorCode::GithubAuthRequired);
    assert_eq!(error.message, "Connect a local GitHub repository first.");
    // 活动记录保留（desktop_backend.py:326-346：_clear_repository 不清记录）。
    let activity = backend.activity();
    let records = activity["records"].as_array().unwrap();
    assert!(!records.is_empty());
}
