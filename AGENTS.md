# Prototype panels

Check git-branch-policy check "$(git branch --show-current)" before the first commit. Keep signing enabled. Commit inputs before creating worktrees.
Run orchestrator_capabilities before T3 delegate_task. For both arena runners and independent interrogate reviewers use codex reasoningEffort medium for gpt-6.3-astra, gpt-6.2-sol, gpt-6.1-terra and gpt-6-luna. Use T3 delegate_task with providerInstanceId claudeAgent and options.effort medium for claude-opus-5-6 and claude-fable-5-2, high for claude-sonnet-5-6. Use claude-opus-5-6 medium for anonymous arena cross-judging. Report missing seats without substitutions.
Use shared read-only design and review sessions or isolated worktrees for edits. Panel members may run simulators only. Ask the parent for firmware checks.
Keep both reference repositories read-only. Never commit firmware, keys, app extracts or lens captures. Use English for files and Conventional Commits.

## Firmware verification

The parent and designated firmware runners may run Renode concurrently on
different hosts. Use one test session per host and respect the local runner
lock. A session may launch one Renode process per device. Wait for those
processes to exit before starting the next session on that host.
