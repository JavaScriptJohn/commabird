# Reporting a security or privacy problem

If text goes into the wrong app or field, one profile reads another, credentials appear, or unexpected sharing occurs, stop testing with personal material. Review the affected destination and revoke any exposed credential through its provider.

Use [GitHub’s private vulnerability report](https://github.com/JavaScriptJohn/commabird/security/advisories/new). Please keep the details out of public issues, pull requests and discussions.

Include the app version or commit, operating system, field type and the settings involved. Describe the result with a short made-up example. Say whether an unintended destination received any text. Omit names, recipients, screenshots, logs, settings files, secrets, audio, clipboard contents and actual dictation.

Settings → System → Local diagnostics shows a limited list of events in a source build. Review it before copying anything. Copying replaces the clipboard, which can be retained by clipboard managers. The source build does not upload diagnostics.

For local development, use a clean profile. Do not run untrusted code on a machine that can reach signing identities, production access tokens or real user data. See [data and network behavior](docs/PRIVACY.md).

## Public build checks

Treat every branch, pull request and workflow log as public. Before pushing, review filenames, generated assets, example text, commit metadata and the full diff. Use GitHub’s private email address for Git commits if you prefer. A scan after publication cannot undo disclosure.

GitHub secret scanning and push protection cover supported patterns. The [public source audit](.github/scripts/check-public.py) also checks Git history and the published demo for private application files, account settings and common credential formats. Gitleaks runs with redacted findings. These checks can miss unfamiliar formats, personal text or information embedded in an image.

Maintainers should inspect proposed workflows, dependency changes and scripts before approving a fork run. Keep workflows on standard GitHub-hosted runners with read-only access, pinned actions and no publisher secrets. Never use a privileged event to execute a contributor’s build. If you suspect a leak, revoke the credential with its issuer before discussing cleanup privately.
