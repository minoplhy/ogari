# Single sign-on (OpenID Connect)

Any OpenID Connect provider works: Gitea/Forgejo, GitLab, Google, Authentik, Authelia,
Keycloak, Kanidm, Pocket ID, Zitadel, …

```env
OGARI_OIDC_PROVIDERS=gitea,authentik
OGARI_OIDC_GITEA_NAME=Gitea
OGARI_OIDC_GITEA_ISSUER=https://git.example.com
OGARI_OIDC_GITEA_CLIENT_ID=…
OGARI_OIDC_GITEA_CLIENT_SECRET=…
# OGARI_OIDC_GITEA_SCOPES=openid profile
```

Register this redirect/callback URL at the provider (it follows `OGARI_BASE_URL`,
including any sub-path):

```
<OGARI_BASE_URL>/auth/<id>/callback      e.g. https://cbs.example.com/auth/gitea/callback
```

**Gitea/Forgejo:** Site administration → Applications (or user Settings → Applications) →
OAuth2 application. The issuer is the Gitea root URL.

## How accounts work

- Only identities **already linked** to an OGARI user can log in. Nobody gets an account
  just by having one at the provider.
- To link: log in (password), open **Account → Single sign-on → Connect …**.
- Identities are keyed by the provider's issuer and subject (`sub`), never by email.
- An admin can see the login methods on the Users page. Nobody can remove their last way to
  log in.
- `OGARI_DISABLE_PASSWORD_LOGIN=true` turns off password login once everyone has linked an
  identity. API keys keep working, and `ogari user reset <name>` remains as a recovery path.

## Security details

- Authorization code flow with **PKCE (S256)**, a single-use `state` stored server-side
  (10 minutes) and bound to the browser with a cookie scoped to `<base>/auth/`.
- The discovery document's `issuer` must match the configured issuer exactly. All endpoints
  must be https (plain http only for localhost).
- The identity comes from the **userinfo** endpoint, called over TLS with the access token
  obtained directly from the token endpoint. OIDC Core §3.1.3.7 allows relying on TLS in
  that case, so no JWT library is involved.
- Callbacks are rate limited per IP.
