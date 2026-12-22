---
title: Pass Workflow Values to Scripts Through the Environment
date: 2026-12-22
category: docs/solutions/conventions/
module: release workflow
problem_type: convention
component: tooling
severity: medium
applies_when:
  - "Using a tag, branch name, title or job output in a workflow run block"
tags: [ci, github-actions, release, shell-injection]
---

# Pass Workflow Values to Scripts Through the Environment

Finding: [SEC-010](../../findings/2026-12-19-security-audit/SEC-010-release-tag-name-is-text-substituted-into-a-bash.md).

## Problem

GitHub replaces `${{ }}` before bash parses a `run` script. Git accepts a tag such as
`v1$(touch${IFS}marker)`, so the release job, which can write releases and sign
attestations, ran part of the tag as a command.

## Solution

Keep the shell in a script under `.github/scripts` and pass the value through `env` as an
argument. `package_release.sh` takes the tag and derives the version itself, so no step
output carries the tag into another script.

`test_package_release.py` runs that script with ordinary and hostile tags and checks the
packaged file names, so quoting mistakes fail too.
