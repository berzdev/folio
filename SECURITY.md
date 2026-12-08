# Security

folio is meant for a trusted home or office network: the web UI and API have **no login**.
Anyone who can reach the port (default `8470`) can scan, read and delete projects. Read
[docs/install.md → Security](docs/install.md#security) for how to restrict access and how foliod
protects against web pages that use your browser to reach it (DNS rebinding, cross-site
requests).

## Reporting a vulnerability

Please report security problems privately via GitHub's
[private vulnerability reporting](https://docs.github.com/en/code-security/security-advisories/guidance-on-reporting-and-writing-information-about-vulnerabilities/privately-reporting-a-security-vulnerability)
(*Security → Report a vulnerability* on the repository page), not in a public issue. Include the
folio version (`foliod --version`), what an attacker needs (network access, a page the user
visits, …) and what they can do.

Bugs that need an attacker who can already reach the port are expected behaviour while folio has
no authentication, unless they reach beyond folio (e.g. reading files outside the data directory
or running commands).
