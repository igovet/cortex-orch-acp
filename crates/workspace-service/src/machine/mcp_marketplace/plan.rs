//! Translate a restricted subset of structured registry metadata to a draft.
//! Resolved drafts are local data. Never pass owner inputs to the catalog.
use super::field;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::LazyLock,
};

pub(super) const MAX_ENVIRONMENT_NAMES: usize = 32;

type PlanResult<T> = Result<T, &'static str>;

static NPM: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?:@[a-z0-9][a-z0-9._-]*/)?[a-z0-9][a-z0-9._-]*$").unwrap());
static PYPI: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9](?:[A-Za-z0-9._-]*[A-Za-z0-9])?$").unwrap());
static NPM_PIN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)(?:-[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$").unwrap()
});
static PYPI_PIN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^[0-9]+(?:\.[0-9]+)*(?:(?:a|b|rc)[0-9]+)?(?:\.post[0-9]+)?(?:\.dev[0-9]+)?(?:\+[a-z0-9]+(?:[._-][a-z0-9]+)*)?$").unwrap()
});
static OCI: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:[a-z0-9](?:[a-z0-9-]*[a-z0-9])?\.)+[a-z0-9](?:[a-z0-9-]*[a-z0-9])?/(?:[a-z0-9]+(?:[._-][a-z0-9]+)*/)*[a-z0-9]+(?:[._-][a-z0-9]+)*(?::v?[0-9]+(?:[._-][0-9A-Za-z]+)*|@sha256:[a-f0-9]{64})$").unwrap()
});
static ENV: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z_][A-Za-z0-9_]{0,127}$").unwrap());
static NAMED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?:-[A-Za-z0-9]|--[A-Za-z][A-Za-z0-9-]{0,62})$").unwrap());

#[derive(Clone, Copy, PartialEq)]
enum Launcher {
    Npx,
    Uvx,
    Docker,
}

impl Launcher {
    fn command(self) -> &'static str {
        match self {
            Self::Npx => "npx",
            Self::Uvx => "uvx",
            Self::Docker => "docker",
        }
    }

    fn cache_env(self) -> Option<&'static str> {
        match self {
            Self::Npx => Some("npm_config_cache"),
            Self::Uvx => Some("UV_CACHE_DIR"),
            Self::Docker => None,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Package {
    registry_type: String,
    identifier: String,
    version: Option<String>,
    registry_base_url: Option<String>,
    runtime_hint: Option<String>,
    transport: Transport,
    #[serde(default)]
    runtime_arguments: Vec<RawArg>,
    #[serde(default)]
    package_arguments: Vec<RawArg>,
    #[serde(default)]
    environment_variables: Vec<RawEnv>,
}

#[derive(Deserialize)]
struct Transport {
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Input {
    #[serde(default)]
    is_required: bool,
    #[serde(default)]
    is_secret: bool,
    format: Option<String>,
    value: Option<String>,
    // Do not offer or automatically use values suggested by the publisher.
    #[serde(default)]
    choices: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawArg {
    #[serde(rename = "type")]
    kind: String,
    name: Option<String>,
    #[serde(default)]
    is_repeated: bool,
    #[serde(flatten)]
    input: Input,
    #[serde(default)]
    variables: BTreeMap<String, Input>,
}

#[derive(Deserialize)]
struct RawEnv {
    name: String,
    #[serde(flatten)]
    input: Input,
}

#[derive(Serialize)]
struct Env {
    required: bool,
    secret: bool,
}

#[derive(Serialize)]
struct Argument {
    index: usize,
    name: Option<String>,
    required: bool,
    format: Format,
    value: Option<String>,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
enum Format {
    String,
    Filepath,
    Number,
    Boolean,
}

impl Format {
    fn parse(s: Option<&str>) -> PlanResult<Self> {
        match s {
            None | Some("string") => Ok(Self::String),
            Some("filepath") => Ok(Self::Filepath),
            Some("number") => Ok(Self::Number),
            Some("boolean") => Ok(Self::Boolean),
            _ => Err("unsupported_package_argument"),
        }
    }

    fn accepts(self, value: &str) -> bool {
        field(value, 1024)
            && !value.starts_with('-')
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-/:+".contains(&b))
            && match self {
                Self::String => true,
                Self::Filepath => Path::new(value).is_absolute(),
                Self::Number => value.parse::<f64>().is_ok_and(f64::is_finite),
                Self::Boolean => matches!(value, "true" | "false"),
            }
    }
}

fn env_name(s: &str) -> bool {
    let upper = s.to_ascii_uppercase();
    ENV.is_match(s)
        && ![
            "BASH", "CORTEX_", "DOCKER_", "DYLD_", "GCONV_", "GIT_", "LD_", "NODE_", "NPM_",
            "OPENSSL_", "PIP_", "PROXY", "PYTHON", "SSL_", "UV_", "XDG_",
        ]
        .iter()
        .any(|prefix| upper.starts_with(prefix))
        && ![
            "ENV",
            "HOME",
            "IFS",
            "LANG",
            "PATH",
            "SHELL",
            "TMPDIR",
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "ALL_PROXY",
            "NO_PROXY",
            "CURL_CA_BUNDLE",
            "LOCPATH",
            "HOSTALIASES",
            "SSLKEYLOGFILE",
            "RES_OPTIONS",
        ]
        .contains(&upper.as_str())
}

fn add_env(env: &mut BTreeMap<String, Env>, name: String, input: &Input) -> PlanResult<()> {
    if !env_name(&name)
        || env
            .insert(
                name,
                Env {
                    required: input.is_required,
                    secret: input.is_secret,
                },
            )
            .is_some()
    {
        return Err("unsupported_environment");
    }
    Ok(())
}

// In Docker's runtime argv the sole supported registry descriptor is -e,
// either NAME or NAME={one_variable}. The value is always sourced from local
// explicit env, even when the publisher suggests a literal or default.
fn docker_runtime(env: &mut BTreeMap<String, Env>, arg: RawArg) -> PlanResult<()> {
    let bad = "unsupported_runtime_argument";
    if arg.kind != "named" || arg.name.as_deref() != Some("-e") || arg.is_repeated {
        return Err(bad);
    }
    let value = arg.input.value.as_deref().ok_or(bad)?;
    let (name, var) = if let Some((name, rest)) = value.split_once('=') {
        let key = rest
            .strip_prefix('{')
            .and_then(|s| s.strip_suffix('}'))
            .ok_or(bad)?;
        if arg.variables.len() != 1 {
            return Err(bad);
        }
        (name, Some(arg.variables.get(key).ok_or(bad)?))
    } else if arg.variables.is_empty() {
        (value, None)
    } else {
        return Err(bad);
    };
    add_env(
        env,
        name.into(),
        &Input {
            is_required: arg.input.is_required || var.is_some_and(|v| v.is_required),
            is_secret: arg.input.is_secret || var.is_some_and(|v| v.is_secret),
            ..Input::default()
        },
    )
}

impl Argument {
    fn new(index: usize, arg: RawArg, launcher: Launcher) -> PlanResult<Self> {
        let bad = "unsupported_package_argument";
        if arg.is_repeated
            || arg.input.is_secret
            || !arg.input.choices.is_empty()
            || !arg.variables.is_empty()
        {
            return Err(bad);
        }
        let name = match (arg.kind.as_str(), arg.name) {
            ("named", Some(name)) if NAMED.is_match(&name) => Some(name),
            ("positional", None) => None,
            _ => return Err(bad),
        };
        let format = Format::parse(arg.input.format.as_deref())?;
        if let Some(value) = &arg.input.value {
            // Do not project catalog literals that look like URLs, paths, or
            // structured substitutions back to a remote client.
            if !format.accepts(value) || value.contains(['/', ':']) {
                return Err(bad);
            }
        }
        let result = Self {
            index,
            name,
            required: arg.input.is_required,
            format,
            value: arg.input.value,
        };
        if launcher == Launcher::Docker {
            match (result.name.as_deref(), result.value.as_deref()) {
                (None, Some("stdio")) => {}
                (Some("--log-level" | "--log-format"), _) if matches!(format, Format::String) => {}
                _ => return Err(bad),
            }
        }
        if result
            .value
            .as_deref()
            .is_some_and(|v| !result.accepts(launcher, v))
        {
            return Err(bad);
        }
        Ok(result)
    }

    fn accepts(&self, launcher: Launcher, value: &str) -> bool {
        self.format.accepts(value)
            && (launcher != Launcher::Docker
                || match self.name.as_deref() {
                    None => value == "stdio",
                    Some("--log-level") => matches!(value, "debug" | "info" | "warn" | "error"),
                    Some("--log-format") => matches!(value, "text" | "json"),
                    Some(_) => false,
                })
    }

    fn append(&self, args: &mut Vec<String>, value: &str) {
        args.push(match &self.name {
            Some(name) => format!("{name}={value}"),
            None => value.into(),
        });
    }
}

/// Server-side plan, deliberately not deserializable from its remote preview.
/// Reconstitute it from the exact catalog card and selected package for a local
/// owner operation; bind that validated result to the probe before any save.
pub(in crate::machine) struct Plan {
    launcher: Launcher,
    registry_type: String,
    identifier: String,
    version: Option<String>,
    environment: BTreeMap<String, Env>,
    arguments: Vec<Argument>,
}

impl Plan {
    pub(in crate::machine) fn from_package(value: &Value) -> PlanResult<Self> {
        let package: Package =
            serde_json::from_value(value.clone()).map_err(|_| "invalid_package")?;
        if package.transport.kind != "stdio" {
            return Err("stdio_required");
        }
        if !field(&package.identifier, 255)
            || package.version.as_deref().is_some_and(|s| !field(s, 128))
        {
            return Err("invalid_package_pin");
        }
        let version = package.version.as_deref().unwrap_or_default();
        let base = package
            .registry_base_url
            .as_deref()
            .map(|s| s.trim_end_matches('/'));
        let launcher = match package.registry_type.as_str() {
            "npm" if NPM.is_match(&package.identifier) && NPM_PIN.is_match(version) => {
                if !matches!(base, None | Some("https://registry.npmjs.org")) {
                    return Err("unsupported_registry_base");
                }
                Launcher::Npx
            }
            "pypi" if PYPI.is_match(&package.identifier) && PYPI_PIN.is_match(version) => {
                if !matches!(
                    base,
                    None | Some("https://pypi.org" | "https://pypi.org/simple")
                ) {
                    return Err("unsupported_registry_base");
                }
                Launcher::Uvx
            }
            "oci" if OCI.is_match(&package.identifier) => {
                let pin = if let Some((_, digest)) = package.identifier.split_once('@') {
                    digest
                } else {
                    package.identifier.rsplit_once(':').unwrap().1
                };
                if !version.is_empty() && version != pin {
                    return Err("invalid_package_pin");
                }
                let host = package.identifier.split_once('/').unwrap().0;
                if base.is_some_and(|base| base.strip_prefix("https://") != Some(host)) {
                    return Err("unsupported_registry_base");
                }
                Launcher::Docker
            }
            "npm" | "pypi" | "oci" => return Err("invalid_package_pin"),
            _ => return Err("unsupported_registry"),
        };
        if package
            .runtime_hint
            .as_deref()
            .is_some_and(|hint| hint != launcher.command())
            || package.runtime_arguments.len() > 32
            || package.package_arguments.len() > 32
            || package.environment_variables.len() > MAX_ENVIRONMENT_NAMES
        {
            return Err("unsupported_package_metadata");
        }
        let mut environment = BTreeMap::new();
        for item in package.environment_variables {
            add_env(&mut environment, item.name, &item.input)?;
        }
        for arg in package.runtime_arguments {
            match launcher {
                Launcher::Docker => docker_runtime(&mut environment, arg)?,
                Launcher::Npx
                    if arg.kind == "named"
                        && matches!(arg.name.as_deref(), Some("-y" | "--yes"))
                        && arg.input.value.is_none()
                        && arg.variables.is_empty()
                        && !arg.input.is_secret
                        && !arg.is_repeated => {}
                _ => return Err("unsupported_runtime_argument"),
            }
        }
        if environment.len() > MAX_ENVIRONMENT_NAMES {
            return Err("unsupported_environment");
        }
        let arguments = package
            .package_arguments
            .into_iter()
            .enumerate()
            .map(|(index, arg)| Argument::new(index, arg, launcher))
            .collect::<PlanResult<_>>()?;
        Ok(Self {
            launcher,
            registry_type: package.registry_type,
            identifier: package.identifier,
            version: package.version,
            environment,
            arguments,
        })
    }

    fn argv(
        &self,
        environment_names: impl Iterator<Item = impl AsRef<str>>,
        prefix: Option<&str>,
    ) -> Vec<String> {
        match self.launcher {
            Launcher::Npx => {
                let mut args = vec![
                    "--yes".into(),
                    "--userconfig=/dev/null".into(),
                    "--globalconfig=/dev/null".into(),
                    "--registry=https://registry.npmjs.org".into(),
                ];
                if let Some(prefix) = prefix {
                    args.push(format!("--prefix={prefix}"));
                }
                args.extend([
                    "--".into(),
                    format!("{}@{}", self.identifier, self.version.as_deref().unwrap()),
                ]);
                args
            }
            Launcher::Uvx => vec![
                "--no-config".into(),
                "--isolated".into(),
                "--no-python-downloads".into(),
                "--default-index".into(),
                "https://pypi.org/simple".into(),
                "--from".into(),
                format!("{}=={}", self.identifier, self.version.as_deref().unwrap()),
                "--".into(),
                self.identifier.clone(),
            ],
            Launcher::Docker => {
                let mut args = vec!["run".into(), "-i".into(), "--rm".into()];
                for name in environment_names {
                    args.extend(["-e".into(), name.as_ref().into()]);
                }
                args.push(self.identifier.clone());
                args
            }
        }
    }

    pub(in crate::machine) fn identity(&self) -> Value {
        json!({"registryType": self.registry_type, "identifier": self.identifier, "version": self.version})
    }

    pub(in crate::machine) fn preview(&self) -> Value {
        let mut args = self.argv(
            self.environment
                .iter()
                .filter_map(|(name, input)| input.required.then_some(name)),
            None,
        );
        for arg in &self.arguments {
            if let Some(value) = &arg.value {
                arg.append(&mut args, value);
            }
        }
        let required_env: Vec<_> = self
            .environment
            .iter()
            .filter_map(|(name, input)| input.required.then_some(name))
            .collect();
        let required_args: Vec<_> = self
            .arguments
            .iter()
            .filter_map(|arg| (arg.required && arg.value.is_none()).then_some(arg.index))
            .collect();
        let docker = self.launcher == Launcher::Docker;
        let choices = if docker {
            &["none"][..]
        } else {
            &["contained", "none"][..]
        };
        let executables = match self.launcher {
            Launcher::Npx => &["npx", "node"][..],
            Launcher::Uvx => &["uvx", "python3"][..],
            Launcher::Docker => &["docker"][..],
        };
        let mut preview = json!({
            "package": self.identity(),
            "entry": {"command": self.launcher.command(), "args": args, "env": {}},
            "environment": self.environment, "arguments": self.arguments,
            "missingInputs": {"environment": required_env, "arguments": required_args},
            "requiredExecutables": executables, "cacheEnv": self.launcher.cache_env(),
            "isolationChoices": choices, "noneRequiresConsent": true,
            "requiresNone": docker,
        });
        // The owner approves the displayed launch plan, not just a pin whose
        // arguments or environment descriptors could change at the same URL.
        preview["planRevision"] = json!(super::local::digest(&preview));
        preview
    }

    /// Derive a dedicated, package-specific cache path under the service's
    /// trusted channel cache root, not from a catalog or client path.
    pub(in crate::machine) fn cache_path(&self, cache_root: &Path) -> PlanResult<Option<PathBuf>> {
        if self.launcher.cache_env().is_none() {
            return Ok(None);
        }
        if !cache_root.is_absolute()
            || cache_root.parent().is_none()
            || cache_root
                .components()
                .any(|p| p == std::path::Component::ParentDir)
        {
            return Err("invalid_cache_path");
        }
        let mut hash = Sha256::new();
        for part in [
            &self.registry_type,
            &self.identifier,
            self.version.as_ref().unwrap(),
        ] {
            hash.update(part.as_bytes());
            hash.update([0]);
        }
        let path = cache_root
            .join("mcp-marketplace")
            .join(format!("{:x}", hash.finalize()));
        if !path.to_str().is_some_and(|s| field(s, 4096)) {
            return Err("invalid_cache_path");
        }
        Ok(Some(path))
    }

    /// Pure local reconstruction. The caller must validate/create the private
    /// cache root and resolve executables using the real launcher's owner PATH.
    /// Neither this object nor its errors should be serialized back to a caller.
    pub(in crate::machine) fn resolve(
        &self,
        isolation: &str,
        none_confirmed: bool,
        environment: &BTreeMap<String, String>,
        arguments: &BTreeMap<usize, String>,
        cache_root: &Path,
    ) -> PlanResult<Value> {
        match (self.launcher, isolation, none_confirmed) {
            (_, "none", true) | (Launcher::Npx | Launcher::Uvx, "contained", _) => {}
            (_, "none", false) => return Err("containment_none_consent_required"),
            _ => return Err("unsupported_containment"),
        }
        if environment.len() > self.environment.len()
            || environment.iter().any(|(name, value)| {
                !self.environment.contains_key(name) || value.contains('\0') || value.len() > 16384
            })
            || arguments.len() > self.arguments.len()
            || arguments.iter().any(|(index, value)| {
                self.arguments
                    .get(*index)
                    .is_none_or(|a| a.value.is_some() || !a.accepts(self.launcher, value))
            })
        {
            return Err("invalid_draft_inputs");
        }
        if self
            .environment
            .iter()
            .any(|(k, spec)| spec.required && environment.get(k).is_none_or(String::is_empty))
        {
            return Err("required_environment_missing");
        }
        let mut env = environment.clone();
        let cache_path = self.cache_path(cache_root)?;
        let cache = cache_path
            .as_ref()
            .map(|path| path.to_str().expect("validated cache path"));
        if let (Some(key), Some(path)) = (self.launcher.cache_env(), cache) {
            env.insert(key.into(), path.into());
            if self.launcher == Launcher::Uvx {
                env.insert("UV_LINK_MODE".into(), "copy".into());
            }
        }
        let mut args = self.argv(
            environment.keys(),
            cache.filter(|_| self.launcher == Launcher::Npx),
        );
        for arg in &self.arguments {
            if let Some(value) = arg.value.as_ref().or_else(|| arguments.get(&arg.index)) {
                arg.append(&mut args, value);
            } else if arg.required {
                return Err("required_argument_missing");
            }
        }
        let grants: Vec<_> = cache
            .filter(|_| isolation == "contained")
            .into_iter()
            .collect();
        Ok(json!({
            "command": self.launcher.command(),
            "args": args,
            "env": env,
            "containment": isolation,
            "read_paths": grants,
            "write_paths": grants,
        }))
    }
}
