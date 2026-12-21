# Reporting a security or privacy problem

If text goes into the wrong app or field, one profile reads another, credentials appear, or unexpected sharing occurs, stop testing with personal material. Review the affected destination and revoke any exposed credential through its provider.

Use [GitHub’s private vulnerability report](https://github.com/JavaScriptJohn/commabird/security/advisories/new). Please keep the details out of public issues, pull requests and discussions.

Include the app version or commit, operating system, field type and the settings involved. Describe the result with a short made-up example. Say whether an unintended destination received any text. Omit names, recipients, screenshots, logs, settings files, secrets, audio, clipboard contents and actual dictation.

Settings → System → Local diagnostics shows a limited list of events in a source build. Review it before copying anything. Copying replaces the clipboard, which can be retained by clipboard managers. The source build does not upload diagnostics.

For local development, use a clean profile. Do not run untrusted code on a machine that can reach signing identities, production access tokens or real user data. See [data and network behavior](docs/PRIVACY.md).
