# Security

## Reporting a vulnerability

Report it privately, through GitHub's private vulnerability reporting:
the **Security** tab of this repository, **Report a vulnerability**. Do
not open a public issue, pull request or discussion for it.

Say what is affected (a module, the `swap` program, the router, a
build), how to reproduce it, and what an attacker gains. A proof on a
local bench (the conformance bench, a local validator) is welcome; never
test against mainnet or against anyone else's deployment.

## What happens next

The maintainers acknowledge the report, work on a fix in private, and
publish an advisory with the fix, crediting you unless you ask
otherwise. This is best effort: there is no promise of a response time
and no bug bounty.

## Scope

In scope: the code of this repository, the `swap` program built from
`program/`, and the builds the repository describes. Out of scope: the
venues' own programs (report those to the venue), and deployments run by
others.
