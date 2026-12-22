---
title: Select CI Jobs for a Stack From Its Tip
date: 2026-12-22
category: docs/solutions/workflow-issues/
module: CI job selection
problem_type: workflow_issue
component: tooling
severity: low
symptoms:
  - "The top pull request of a stack runs checks only for its own diff"
  - "A label added right after opening a pull request is ignored"
root_cause: wrong_api
resolution_type: workflow_improvement
tags: [ci, github-actions, stacked-pull-requests, labels]
---

# Select CI Jobs for a Stack From Its Tip

## Solution

- Compare every pull request with the point where it left the default branch
  (`origin/master...HEAD`). For an ordinary pull request that is the base commit it was
  merged into, so one rule covers both cases.
- Read labels from the API when the job runs. The event payload predates labels added
  after opening, and a re-run replays the old payload.
- A path filter on a workflow trigger compares with the base branch and sees no labels.
  Put such a workflow behind the selector as a reusable workflow.

## Pitfall

A reusable workflow cannot request a permission its caller lacks, even in a job that would
be skipped. Reading labels inside `build-linux-arm64.yml` would have stopped `Release`
from starting.
