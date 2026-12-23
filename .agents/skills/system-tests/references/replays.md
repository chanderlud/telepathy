# Replays and repeated runs

These commands use the local runner. `run-privileged.sh` takes the same arguments.

## Replay a failure

Reuse the seed of the failed run. The local runner records it in `manifest.json`. The privileged runner writes no manifest, but pytest prints `system_test_order_seed=...` in its header and beside each failure.

Rerun the whole collection with that seed first, then only the failing test:

```sh
SYSTEM_TEST_ORDER_SEED='<seed>' \
SYSTEM_TEST_ARTIFACTS_DIR="$HOME/.cache/telepathy-system-tests-artifacts/replay-seed" \
  system-tests/run-in-user-namespace.sh \
  ~/.cache/telepathy-system-tests-venv/bin/python -m pytest system-tests/tests \
  --test-iterations '<iterations>' --save-artifacts failures

SYSTEM_TEST_ORDER_SEED='<seed>' \
SYSTEM_TEST_ARTIFACTS_DIR="$HOME/.cache/telepathy-system-tests-artifacts/replay-nodeid" \
  system-tests/run-in-user-namespace.sh \
  ~/.cache/telepathy-system-tests-venv/bin/python -m pytest '<failing-nodeid>' \
  --test-iterations '<iterations>' --save-artifacts all
```

For a nodeid containing `iter-N`, set `<iterations>` to at least `N + 1` in both commands so that pytest collects it.

## Ten-pass validation

This is optional, for concurrency-sensitive changes whose failures depend on test order. Run the passes one after another, each with its own seed and artifact directory:

```sh
status=0
for pass in $(seq 1 10); do
  SYSTEM_TEST_ORDER_SEED="local-pass-${pass}" \
  SYSTEM_TEST_ARTIFACTS_DIR="$HOME/.cache/telepathy-system-tests-artifacts/pass-${pass}" \
    system-tests/run-in-user-namespace.sh \
    ~/.cache/telepathy-system-tests-venv/bin/python -m pytest system-tests/tests \
    --test-iterations 1 --save-artifacts failures || status=1
done
exit "${status}"
```

Report each pass's seed, artifact directory and result.

Each test attempt may take 240 seconds and is rerun twice, so one iteration can spend 12 minutes on a single stuck test. `--test-iterations` multiplies that.
