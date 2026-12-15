# P1.3.4 screenshots

Native captures of the RustBase window only (by window ID), at 1280×800 and 900×600, against a disposable TLS PostgreSQL and a mock Supabase API with in-memory keychain. No real projects or credentials.

- `before/` — `origin/main` at 0a2a239: launch screen, the full-page PostgreSQL form and the Supabase token form.
- `after/` — `feat/connection-experience`: every state in the P1.3.4 brief. Files are `<width>-<nn>-<state>.png`; the PostgreSQL states come from `--script connection-fixture`, the Supabase states from `--script supabase-fixture` (numbering is per fixture).

Not captured: the Connect dropdown menu itself (the fixtures dispatch its actions rather than clicking it).
