# Changelog

All notable changes to this project are documented here. The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/).

> For the full commit history, see `git log`. Official assets and release notes are published on GitHub Releases.

## [Unreleased]

### Added

- Three runtime-source cards (Auto / Bundled / System), with bundled-version download, custom directory selection and install progress.
- Multiple system dsh paths and version probing (subprocess timeout, process-tree cleanup, result caching).
- Switching progress feedback, re-entrancy guard and status mirroring during switches; fixes for frozen switching, an unclosable settings panel and long paths pushing action buttons off-screen.
- Port-release confirmation after stopping Harness, with orphan-process cleanup.
- Auto-fallback on switch failure: separate toggles for "clearly broken" and "silent timeout" (both on by default); silent timeout falls back at most once per app session.
- "Retry on startup timeout" toggle for normal start/restart (on by default, 3 retries; when off, the first timeout fails fast).
- Offline bundled-runtime packaging (`--with-runtime`, dsh/Node not bundled by default), first-run SHA-256 verification, cross-platform extraction and Unix executable-bit repair.
- Chinese/English documentation, contributing guide, code of conduct, security policy and issue/PR templates.

### Fixed

- Switching the system dsh version no longer overwrites the bundled-version lock field (`dsh_version`); a separate system-version trace field was added.
- Premature "startup complete" notifications during switching and a brief blank screen after closing the settings panel.

## [0.0.6]

- Current development version. See commit history and official Releases for details.

[Unreleased]: https://github.com/sduwall/wall-deepseek-harness-desk/compare/v0.0.6...HEAD
