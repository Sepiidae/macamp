# Security policy

## Supported versions

Security fixes go into the latest release only. RustyAmp updates itself (or through your package
manager), so please update before reporting.

| Version        | Supported |
| -------------- | --------- |
| Latest release | Yes       |
| Older releases | No        |

## Reporting a vulnerability

**Please don't open a public issue for security problems.**

Report it privately through GitHub:
[Report a vulnerability](https://github.com/Sepiidae/rustyamp/security/advisories/new)
(the **Security** tab, then **Report a vulnerability**).

Please include:

- what the problem is and what an attacker could do with it,
- the RustyAmp version and operating system,
- steps or a proof of concept to reproduce it.

You should get a reply within a week. We'll keep you updated while it's fixed, and credit you in
the advisory unless you'd rather we didn't.

## Scope

Areas worth special attention:

- **Network-facing features:** the web remote, the MCP server, DLNA/UPnP and SMB discovery, and
  HDHomeRun streaming. These read data from other devices on your network.
- **File parsing:** media files, playlists and `.wsz` skins.
- **Updates:** the update feed (`latest.json`), installers and package repositories.

Out of scope: problems that need an attacker who already controls your user account or your
machine, and bugs in third-party software (report those to the project that makes it).
