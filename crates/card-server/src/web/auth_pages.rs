use crate::db::ShareLink;
use axum::response::{Html, IntoResponse};

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

pub async fn login_page() -> impl IntoResponse {
    Html(LOGIN_HTML)
}

pub fn render_share_page(owner_name: &str, share: &ShareLink) -> String {
    let owner = escape_html(owner_name);
    let label = if share.label.is_empty() {
        "Shared Library".to_string()
    } else {
        escape_html(&share.label)
    };
    let scope = share.scope.as_str();
    let prices = if share.show_prices { "Shown" } else { "Hidden" };
    let locations = if share.show_locations { "Shown" } else { "Hidden" };

    format!(
        r#"<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width,initial-scale=1">
  <title>{owner} — {label} (View Only)</title>
  <style>
    body {{ font-family: system-ui, -apple-system, sans-serif; background: #0f172a; color: #e2e8f0; margin: 0; padding: 2rem; }}
    .card {{ max-width: 680px; margin: 2rem auto; background: #1e293b; border: 1px solid #334155; border-radius: 12px; padding: 1.5rem 2rem; }}
    .badge {{ display: inline-block; background: #065f46; color: #a7f3d0; font-size: 0.78rem; padding: 0.2rem 0.6rem; border-radius: 999px; font-weight: 600; }}
    h1 {{ margin: 0.5rem 0 0.25rem; font-size: 1.5rem; }}
    .meta {{ color: #94a3b8; font-size: 0.9rem; margin-bottom: 1.25rem; }}
    dl {{ display: grid; grid-template-columns: auto 1fr; gap: 0.5rem 1.25rem; margin: 0; }}
    dt {{ color: #94a3b8; }}
    dd {{ margin: 0; font-weight: 500; }}
  </style>
</head>
<body>
  <div class="card">
    <span class="badge">VIEW ONLY</span>
    <h1>{owner} &mdash; {label}</h1>
    <div class="meta">Read-only shared access on Card Scanner</div>
    <dl>
      <dt>Scope</dt><dd>{scope}</dd>
      <dt>Prices</dt><dd>{prices}</dd>
      <dt>Locations</dt><dd>{locations}</dd>
    </dl>
  </div>
</body>
</html>"#
    )
}

const LOGIN_HTML: &str = r#"<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width,initial-scale=1">
  <title>Card Scanner — Sign In</title>
  <style>
    body { font-family: system-ui, -apple-system, sans-serif; background: #0f172a; color: #e2e8f0; margin: 0; min-height: 100vh; display: grid; place-items: center; }
    .box { width: 100%; max-width: 380px; background: #1e293b; border: 1px solid #334155; border-radius: 12px; padding: 2rem; box-sizing: border-box; }
    h1 { margin: 0 0 0.25rem; font-size: 1.4rem; }
    p.sub { margin: 0 0 1.5rem; color: #94a3b8; font-size: 0.9rem; }
    label { display: block; font-size: 0.85rem; color: #cbd5e1; margin-bottom: 0.35rem; }
    input { width: 100%; box-sizing: border-box; padding: 0.6rem 0.75rem; border-radius: 8px; border: 1px solid #475569; background: #0f172a; color: #f8fafc; margin-bottom: 1rem; font-size: 0.95rem; }
    button { width: 100%; padding: 0.7rem; border-radius: 8px; border: 0; background: #10b981; color: #052e16; font-weight: 700; font-size: 0.95rem; cursor: pointer; }
    button:hover { background: #34d399; }
    .err { color: #fca5a5; font-size: 0.85rem; margin-bottom: 1rem; min-height: 1.2em; }
    [hidden] { display: none !important; }
  </style>
</head>
<body>
  <div class="box">
    <h1 id="title">Sign In</h1>
    <p class="sub" id="sub">Card Scanner Server</p>
    <div class="err" id="err"></div>
    <form id="form">
      <label for="username">Username</label>
      <input id="username" name="username" autocomplete="username" required>
      <div id="dn-wrap" hidden>
        <label for="display_name">Display name</label>
        <input id="display_name" name="display_name">
      </div>
      <label for="password">Password</label>
      <input id="password" name="password" type="password" autocomplete="current-password" required>
      <button type="submit" id="btn">Sign In</button>
    </form>
  </div>
  <script>
    let bootstrap = false;
    async function init() {
      const r = await fetch('/api/auth/status');
      const d = await r.json();
      if (d.authenticated) { location.href = '/'; return; }
      bootstrap = !!d.needs_bootstrap;
      if (bootstrap) {
        document.getElementById('title').textContent = 'Create Admin Account';
        document.getElementById('sub').textContent = 'First-time setup — existing single-user data will be adopted into this account.';
        document.getElementById('dn-wrap').hidden = false;
        document.getElementById('btn').textContent = 'Create Admin';
      }
    }
    document.getElementById('form').addEventListener('submit', async (e) => {
      e.preventDefault();
      const err = document.getElementById('err');
      err.textContent = '';
      const payload = {
        username: document.getElementById('username').value,
        password: document.getElementById('password').value,
      };
      if (bootstrap) payload.display_name = document.getElementById('display_name').value;
      const endpoint = bootstrap ? '/api/auth/bootstrap' : '/api/auth/login';
      const r = await fetch(endpoint, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(payload),
      });
      const d = await r.json().catch(() => ({}));
      if (!r.ok) { err.textContent = d.error || 'Request failed'; return; }
      location.href = '/';
    });
    init();
  </script>
</body>
</html>"#;
