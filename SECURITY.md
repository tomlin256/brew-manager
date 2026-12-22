# Security Policy

## Supported versions

Security fixes go into the next release. Only the latest release is supported: update to it before reporting, and check that the problem is still there.

| Version | Supported |
|---|---|
| Latest release | Yes |
| Older releases | No |

## Reporting a vulnerability

Please do not report a security problem in a public issue, pull request or discussion.

Report it privately through GitHub: on the repository's [Security tab](https://github.com/tomlin256/brew-manager/security), choose **Report a vulnerability**. Only you and the maintainer can see the report.

Please include:

- the Brew Manager version, and how you installed it (Homebrew cask, disk image or source);
- your macOS and Homebrew versions;
- what the problem is and what an attacker could do with it;
- steps to reproduce it, or a proof of concept;
- any fix you suggest.

## What to expect

Brew Manager is maintained by one person in their spare time, so replies are best effort. You can expect:

1. an acknowledgement of your report;
2. an assessment of whether it is a vulnerability, and how serious it is;
3. a fix in a new release, with a published GitHub security advisory that credits you, unless you ask not to be named.

Please keep the problem private until the fix is released and the advisory is published.

## Scope

Of most interest are problems that let someone other than the Mac's user:

- make Brew Manager run a command, or a `brew` command it should not;
- read or capture the administrator password typed into the app's password dialog (`askpass`);
- change what Brew Manager upgrades or installs, or make it act without the user's confirmation.

Vulnerabilities in Homebrew itself, or in the packages it installs, belong to [Homebrew](https://github.com/Homebrew/brew/security) or to those packages' maintainers.
