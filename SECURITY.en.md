# Security Policy

English · [简体中文](SECURITY.md)

## Supported Versions

The project is currently in the 0.x pre-release stage. Security fixes are generally provided only for the latest stable release; please upgrade before reporting an issue on older versions.

| Version | Security fixes |
| --- | --- |
| Latest 0.x | ✅ |
| Older 0.x | ❌ (please upgrade) |

## Reporting a Vulnerability

**Please do not disclose an unfixed vulnerability in a public issue.**

Report it privately through one of the following channels:

- GitHub private security advisory: <https://github.com/sduwall/wall-deepseek-harness-desk/security/advisories/new>
- Or contact the maintainers through the public channels listed in the README / commit history.

Please include, where possible:

1. Vulnerability type and impact (e.g. local privilege escalation, arbitrary command execution, sensitive data disclosure, update-verification bypass);
2. Affected versions, operating systems and reproduction steps;
3. A proof of concept or minimal reproducer;
4. Suggested fix, if any.

We aim to acknowledge reports within 72 hours and coordinate disclosure after a fix is verified. We will credit reporters in release notes unless anonymity is requested.

## Security Design Notes

- The Harness backend listens on loopback (`127.0.0.1`) ports `3080–3099` with a random access token by default; the port should not be exposed to the public internet.
- The offline runtime archive (`runtime.zip`) is verified by filename and SHA-256 before first installation; online updates are integrity-checked as well.
- When cloud sync is enabled, device-side data is encrypted with AES-256-GCM and the key stays on the local machine.
- The app does not upload personal files without user consent; see the source code and settings UI for the exact network behavior.

## Third-Party Components

This project depends on third-party software including Tauri, React, Rust crates, Node.js and `@deepseek-ai/dsh` (dsh).

- For vulnerabilities in third-party dependencies, please report them to the respective upstream projects.
- dsh is developed by DeepSeek AI. This project is an independent third-party client and is not affiliated with, endorsed by, or sponsored by DeepSeek AI.
- The project does not bundle dsh/Node.js by default; offline bundled packages are built by maintainers or users themselves, and distribution/licensing responsibility lies with the builder.

## Disclosure Policy

We prefer to disclose details after a fix is released. If a vulnerability is already being exploited or poses a clear risk, we may release a fix and mitigation guidance earlier.
