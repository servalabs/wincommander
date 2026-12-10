// SPDX-License-Identifier: AGPL-3.0-or-later
// Test double for `Env`: in-memory files, a manual clock, a scripted licence server. No network,
// no registry, no real files, no sleeping.

use super::local_enrolment::LocalEnrolment;
use super::ports::{ActivateReply, Env, FileRead, KeyFile};
use crate::rollout_update::{ShareOps, StageError, StageKind};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use wincmd_rollout::{ProvisionArgs, ProvisionResult, RESULT_FILE};

#[derive(Clone, Copy)]
pub enum StageMode {
    Ok,
    Mismatch,
    Io,
}

pub struct FakeEnv {
    pub now: i64,
    pub jitter: f64,
    pub slept: Vec<u32>,
    pub admin: bool,
    pub version: String,
    pub files: BTreeMap<String, Vec<u8>>,
    pub external: BTreeMap<String, Vec<u8>>,
    /// Names (rollout files, key file, external paths) that exist but fail the owner/permission check.
    pub untrusted: BTreeSet<String>,
    pub results: Vec<(Option<String>, Vec<u8>)>,
    pub key: Option<String>,
    pub key_unusable: bool,
    pub paid: bool,
    pub replies: VecDeque<ActivateReply>,
    pub activate_calls: Vec<String>,
    pub pro_present: bool,
    /// What the PC's own files say about an enrolment (the enrolment record), never enrol-result.json.
    pub local_enrolment: LocalEnrolment,
    pub pro_exit: Option<i32>,
    pub pro_runs: Vec<String>,
    /// The extra arguments of each `pro_runs` entry, in the same order.
    pub pro_args: Vec<Vec<String>>,
    pub launched: Vec<PathBuf>,
    pub launch_fails: bool,
    pub events: Vec<String>,
    pub policy_share: Option<String>,
    pub policy_machine_mode: bool,
    pub manifest: Result<Vec<u8>, String>,
    pub stage_mode: StageMode,
    pub staged: Vec<(String, String, StageKind)>,
    pub installed_pro: Option<String>,
    pub pro_trusted: bool,
    pub install_ok: bool,
    pub installs: Vec<String>,
}

impl FakeEnv {
    pub fn new() -> Self {
        Self {
            now: 1_800_000_000,
            jitter: 0.5,
            slept: Vec::new(),
            admin: true,
            version: "3.6.9".into(),
            files: BTreeMap::new(),
            external: BTreeMap::new(),
            untrusted: BTreeSet::new(),
            results: Vec::new(),
            key: Some("WC-TEST-KEY-0001".into()),
            key_unusable: false,
            paid: false,
            replies: VecDeque::new(),
            activate_calls: Vec::new(),
            pro_present: true,
            local_enrolment: LocalEnrolment::NotEnrolled,
            pro_exit: Some(0),
            pro_runs: Vec::new(),
            pro_args: Vec::new(),
            launched: Vec::new(),
            launch_fails: false,
            events: Vec::new(),
            policy_share: None,
            policy_machine_mode: false,
            manifest: Err("no manifest".into()),
            stage_mode: StageMode::Ok,
            staged: Vec::new(),
            installed_pro: None,
            pro_trusted: true,
            install_ok: true,
            installs: Vec::new(),
        }
    }

    pub fn reply(mut self, reply: ActivateReply) -> Self {
        self.replies.push_back(reply);
        self
    }

    pub fn refused(status: u16, code: Option<&str>, reason: Option<&str>, retry_after: Option<u32>) -> ActivateReply {
        ActivateReply::Refused { status, code: code.map(Into::into), reason: reason.map(Into::into), retry_after_secs: retry_after }
    }

    /// The last result written (the default location or the override).
    pub fn last_result(&self) -> ProvisionResult {
        let (_, bytes) = self.results.last().expect("a result file was written");
        serde_json::from_slice(bytes).expect("result file is valid")
    }

    pub fn last_result_text(&self) -> String {
        String::from_utf8(self.results.last().expect("a result file was written").1.clone()).unwrap()
    }

    pub fn has(&self, name: &str) -> bool {
        self.files.contains_key(name)
    }

    pub fn run(&mut self, args: &ProvisionArgs) -> i32 {
        super::pass::run_pass(self, args)
    }
}

pub fn args(flags: &[&str]) -> ProvisionArgs {
    let mut all = vec!["--provision".to_string(), "--stagger-max-seconds".into(), "0".into()];
    all.extend(flags.iter().map(|f| f.to_string()));
    wincmd_rollout::parse_provision_args(&all).unwrap().unwrap()
}

impl Env for FakeEnv {
    fn now(&self) -> i64 {
        self.now
    }
    fn jitter(&mut self) -> f64 {
        self.jitter
    }
    fn sleep(&mut self, secs: u32) {
        self.slept.push(secs);
        self.now += i64::from(secs);
        self.events.push(format!("sleep {secs}"));
    }
    fn is_admin(&self) -> bool {
        self.admin
    }
    fn app_version(&self) -> String {
        self.version.clone()
    }
    fn read_file(&self, name: &str) -> FileRead {
        if self.untrusted.contains(name) {
            return FileRead::Untrusted;
        }
        self.files.get(name).cloned().map_or(FileRead::Missing, FileRead::Data)
    }
    fn write_file(&mut self, name: &str, bytes: &[u8]) -> Result<(), String> {
        self.files.insert(name.to_string(), bytes.to_vec());
        Ok(())
    }
    fn remove_file(&mut self, name: &str) -> Result<(), String> {
        self.files.remove(name);
        Ok(())
    }
    fn read_external(&self, path: &str) -> FileRead {
        if self.untrusted.contains(path) {
            return FileRead::Untrusted;
        }
        self.external.get(path).cloned().map_or(FileRead::Missing, FileRead::Data)
    }
    fn launch_installer(&mut self, staged: &Path) -> Result<(), String> {
        self.events.push(format!("launch after {} results", self.results.len()));
        self.launched.push(staged.to_path_buf());
        if self.launch_fails { Err("cannot start".into()) } else { Ok(()) }
    }
    fn write_result(&mut self, override_path: Option<&str>, bytes: &[u8]) -> Result<(), String> {
        self.results.push((override_path.map(Into::into), bytes.to_vec()));
        if override_path.is_none() {
            self.files.insert(RESULT_FILE.to_string(), bytes.to_vec());
        }
        Ok(())
    }
    fn read_key(&self, _path: Option<&str>) -> KeyFile {
        if self.untrusted.contains("licence-key-file") {
            return KeyFile::Untrusted;
        }
        match (&self.key, self.key_unusable) {
            (_, true) => KeyFile::Unusable,
            (Some(key), false) => KeyFile::Key(zeroize::Zeroizing::new(key.clone())),
            (None, false) => KeyFile::Missing,
        }
    }
    fn holds_paid_licence(&self) -> bool {
        self.paid
    }
    fn activate(&mut self, key: &str) -> ActivateReply {
        self.activate_calls.push(key.to_string());
        let reply = self.replies.pop_front().expect("an unscripted activation call");
        if reply == ActivateReply::Activated {
            self.paid = true;
        }
        reply
    }
    fn pro_present(&self) -> bool {
        self.pro_present
    }
    fn local_enrolment(&self) -> LocalEnrolment {
        self.local_enrolment
    }
    fn policy_machine_mode(&self) -> bool {
        self.policy_machine_mode
    }

    fn run_pro(&mut self, subcommand: &str, args: &[&str]) -> Option<i32> {
        self.pro_runs.push(subcommand.to_string());
        self.pro_args.push(args.iter().map(|arg| (*arg).to_string()).collect());
        self.pro_exit
    }
}

impl ShareOps for FakeEnv {
    fn policy_share(&self) -> Option<String> {
        self.policy_share.clone()
    }
    fn read_share_manifest(&self, _source: &str) -> Result<Vec<u8>, String> {
        self.manifest.clone()
    }
    fn stage_from_share(&mut self, _source: &str, file: &str, sha256: &str, kind: StageKind) -> Result<PathBuf, StageError> {
        self.staged.push((file.to_string(), sha256.to_string(), kind));
        match self.stage_mode {
            StageMode::Ok => Ok(PathBuf::from(format!("C:\\staged\\{file}"))),
            StageMode::Mismatch => Err(StageError::HashMismatch),
            StageMode::Io => Err(StageError::Io),
        }
    }
    fn installed_pro_sha256(&self) -> Option<String> {
        self.installed_pro.clone()
    }
    fn pro_hash_trusted(&self, _sha256: &str) -> bool {
        self.pro_trusted
    }
    fn install_staged_pro(&mut self, staged: &Path, version: &str, _sha256: &str) -> Result<(), String> {
        self.installs.push(format!("{} {version}", staged.display()));
        if self.install_ok { Ok(()) } else { Err("replace failed".into()) }
    }
}
