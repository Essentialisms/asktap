# Security

AskTap can send messages to agents that run on your machine. That makes its own access worth guarding.

## What protects you

- The desk listens on 127.0.0.1 unless you choose otherwise.
- Every request needs the key in `~/.asktap/token` (readable only by you) or a browser cookie. A browser gets its cookie from a one-time link that expires after 10 minutes.
- Requests for unknown host names and posts from other websites are refused, so a web page can't use your browser to reach the desk.
- An answer is passed to the agent as one plain argument, never through a shell. AskTap adds no permission options.
- Pages contain no scripts, and text from agents is always escaped.
- Hooks keep the question text and the session's id and folder. Tool inputs are dropped, except the questions themselves.
- The audit log (`~/.asktap/state/audit.jsonl`) records which answer went where and when, without the text.

## What doesn't

- Any program running as your user can read `~/.asktap`, as it can read your agents' own files.
- With `--listen`, traffic on that network is not encrypted.

## Reporting

Please use "Report a vulnerability" on the repository's Security tab, not a public issue.
