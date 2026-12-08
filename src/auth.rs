//! Authentication and authorization.
//!
//! The herald accepts an OIDC access token (from oauth2-proxy's
//! `X-Forwarded-Access-Token` header or `Authorization: Bearer …`), checks its
//! signature against the issuer's published keys, and then evaluates an access
//! control list. Each ACL rule names the actions it covers and a CEL expression
//! over these variables:
//!
//! - `claims`   — the token's claims, e.g. `claims.realm_access.roles`
//! - `action`   — e.g. `"tasks:execute"`
//! - `resource` — `{"task": …, "dataset": …, "requested_by": …}`, empty strings
//!   where not relevant; `requested_by` is the `sub` of whoever started the
//!   execution an output or chat belongs to
//!
//! An action is allowed if any rule covering it evaluates to `true`; everything
//! else is denied. A rule that fails to evaluate (e.g. a missing claim) counts
//! as `false`.

use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, bail};
use jsonwebtoken::jwk::JwkSet;
use jsonwebtoken::{DecodingKey, Validation, decode, decode_header};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::RwLock;

pub const ACTIONS: &[&str] = &["tasks:read", "tasks:execute", "events:read", "outputs:read", "chat:write"];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AclFile {
    token: TokenConfig,
    rules: Vec<RuleConfig>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TokenConfig {
    issuer: String,
    audience: String,
    /// Where the UI's "log out" link goes.
    #[serde(default)]
    logout_url: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RuleConfig {
    name: String,
    actions: Vec<String>,
    when: String,
}

struct Rule {
    name: String,
    actions: Vec<String>,
    program: cel::Program,
}

/// The authenticated caller.
#[derive(Clone, Debug)]
pub struct Principal {
    pub claims: Value,
}

impl Principal {
    pub fn subject(&self) -> &str {
        self.claims["sub"].as_str().unwrap_or("")
    }

    pub fn username(&self) -> &str {
        self.claims["preferred_username"].as_str().unwrap_or_else(|| self.subject())
    }
}

/// What an action applies to.
#[derive(Default, Serialize)]
pub struct Resource<'a> {
    pub task: &'a str,
    pub dataset: &'a str,
    pub requested_by: &'a str,
}

pub struct Auth {
    issuer: String,
    audience: String,
    pub logout_url: Option<String>,
    rules: Vec<Rule>,
    jwks: RwLock<Option<JwkSet>>,
    http: reqwest::Client,
}

impl Auth {
    /// Reads and compiles the ACL file. Keys are fetched on first use.
    pub fn load(path: &Path) -> anyhow::Result<Arc<Self>> {
        let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        let file: AclFile = serde_yaml_ng::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
        let mut rules = Vec::new();
        for r in file.rules {
            for action in &r.actions {
                if action != "*" && !ACTIONS.contains(&action.as_str()) {
                    bail!("rule {:?}: unknown action {action:?}, expected one of {ACTIONS:?} or \"*\"", r.name);
                }
            }
            let program =
                cel::Program::compile(&r.when).map_err(|e| anyhow::anyhow!("rule {:?}: {e}", r.name))?;
            rules.push(Rule { name: r.name, actions: r.actions, program });
        }
        Ok(Arc::new(Self {
            issuer: file.token.issuer.trim_end_matches('/').to_string(),
            audience: file.token.audience,
            logout_url: file.token.logout_url,
            rules,
            jwks: RwLock::new(None),
            http: reqwest::Client::new(),
        }))
    }

    /// Verifies signature, expiry, issuer and audience; returns the claims.
    pub async fn verify(&self, token: &str) -> anyhow::Result<Principal> {
        let header = decode_header(token)?;
        let kid = header.kid.context("token has no key id")?;
        let jwk = match self.find_key(&kid).await {
            Some(jwk) => jwk,
            None => {
                // Unknown key: the issuer may have rotated keys.
                self.refresh_keys().await?;
                self.find_key(&kid).await.context("token signed with an unknown key")?
            }
        };
        let mut validation = Validation::new(header.alg);
        validation.set_issuer(&[&self.issuer]);
        validation.set_audience(&[&self.audience]);
        let data = decode::<Value>(token, &DecodingKey::from_jwk(&jwk)?, &validation)?;
        Ok(Principal { claims: data.claims })
    }

    /// Name of the first rule that allows `action` on `resource`, if any.
    pub fn allowing_rule(&self, principal: &Principal, action: &str, resource: &Resource) -> Option<&str> {
        let mut ctx = cel::Context::default();
        ctx.add_variable("claims", &principal.claims).ok()?;
        ctx.add_variable("action", action).ok()?;
        ctx.add_variable("resource", resource).ok()?;
        self.rules
            .iter()
            .filter(|r| r.actions.iter().any(|a| a == "*" || a == action))
            .find(|r| match r.program.execute(&ctx) {
                Ok(v) => v == cel::Value::Bool(true),
                Err(e) => {
                    eprintln!("acl: rule {:?} could not be evaluated for {}: {e}", r.name, principal.username());
                    false
                }
            })
            .map(|r| r.name.as_str())
    }

    async fn find_key(&self, kid: &str) -> Option<jsonwebtoken::jwk::Jwk> {
        self.jwks.read().await.as_ref()?.find(kid).cloned()
    }

    async fn refresh_keys(&self) -> anyhow::Result<()> {
        let discovery: Value = self
            .http
            .get(format!("{}/.well-known/openid-configuration", self.issuer))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await
            .context("reading OIDC discovery document")?;
        let jwks_uri = discovery["jwks_uri"].as_str().context("discovery document has no jwks_uri")?;
        let jwks: JwkSet = self.http.get(jwks_uri).send().await?.error_for_status()?.json().await?;
        *self.jwks.write().await = Some(jwks);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn principal(claims: Value) -> Principal {
        Principal { claims }
    }

    #[test]
    fn demo_acl_rules() {
        let auth = Auth::load(Path::new("demo/auth/acl.yaml")).unwrap();
        let alice = principal(serde_json::json!({
            "preferred_username": "alice",
            "realm_access": {"roles": ["heralds-researcher"]},
            "groups": ["/site-heidelberg"],
        }));
        let carol = principal(serde_json::json!({
            "preferred_username": "carol",
            "realm_access": {"roles": ["heralds-researcher"]},
            "groups": ["/site-frankfurt"],
        }));
        let bob = principal(serde_json::json!({
            "preferred_username": "bob",
            "realm_access": {"roles": ["heralds-viewer"]},
        }));
        let dave = principal(serde_json::json!({ "preferred_username": "dave" }));
        let task = |t| Resource { task: t, ..Default::default() };
        let dataset = |d| Resource { dataset: d, ..Default::default() };

        assert!(auth.allowing_rule(&alice, "tasks:execute", &task("patient-report")).is_some());
        assert!(auth.allowing_rule(&carol, "tasks:execute", &task("patient-report")).is_none());
        assert!(auth.allowing_rule(&carol, "tasks:execute", &task("fhir2pdf")).is_some());
        assert!(auth.allowing_rule(&bob, "tasks:execute", &task("fhir2pdf")).is_none());
        assert!(auth.allowing_rule(&bob, "events:read", &Resource::default()).is_some());
        assert!(auth.allowing_rule(&bob, "outputs:read", &dataset("report")).is_some());
        assert!(auth.allowing_rule(&bob, "outputs:read", &dataset("patients")).is_none());
        assert!(auth.allowing_rule(&dave, "events:read", &Resource::default()).is_none());

        let alice = principal(serde_json::json!({
            "sub": "alice-id", "preferred_username": "alice",
            "realm_access": {"roles": ["heralds-researcher"]},
        }));
        let chat = |by| Resource { task: "data-chat", requested_by: by, ..Default::default() };
        assert!(auth.allowing_rule(&alice, "chat:write", &chat("alice-id")).is_some());
        assert!(auth.allowing_rule(&alice, "chat:write", &chat("someone-else")).is_none());
        assert!(auth.allowing_rule(&alice, "outputs:read", &Resource { dataset: "chat", requested_by: "alice-id", ..Default::default() }).is_some());
        assert!(auth.allowing_rule(&bob, "outputs:read", &Resource { dataset: "chat", requested_by: "alice-id", ..Default::default() }).is_none());
    }
}
