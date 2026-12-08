# Skill versions

A skill is a prompt that ships separately from the agent: a `SKILL.md` someone edits, a plugin update, a bundled skill that changes with each Claude Code release. When one changes, the agent behaves differently, and nothing on your machine tells you that this happened or whether it made things better or worse.

ccstats treats each skill load as a version: the skill's name plus a hash of the text the model actually received. With that you can ask the same question you would ask of any release: *what changed, and what did it do to cost and behaviour?*

## Why not use Claude Code's own digest

Claude Code already writes a `digests` array next to `names` in the `skill_listing` attachment, one 16-hex-character value per skill. It looks like a version id. It is not one for our purposes.

We tested it with a throwaway skill and three headless sessions:

| Change between sessions | Digest |
|---|---|
| none | `231ba1e7f904768e` |
| body only | `231ba1e7f904768e` (unchanged) |
| description only | `a7108ed94624e67a` (changed) |

The digest covers the **listing entry** (what the model sees before it chooses a skill), not the **body** (what it reads after choosing). That makes sense for Claude Code: the listing is what it re-sends on every call. But the body is where a skill's behaviour lives.

Real history makes the gap concrete. Across one machine's transcripts, `dataviz` was loaded under Claude Code 2.1.335 and 2.1.336 with two different bodies, and its listing digest did not change. Going the other way, `claude-api` has had three different digests with the same description text, so the digest also covers something beyond the visible description. The listing digest stays useful as a second signal, a cheap "the listing entry changed", for every available skill, loaded or not.

## What ccstats hashes

After a Skill call, Claude Code adds a user message marked `isMeta` that holds the skill body. Its `sourceToolUseID` names the Skill call it belongs to.

1. **Match by id.** Bodies are matched to their call by `sourceToolUseID`. Earlier versions of ccstats matched a body to the most recent Skill call, which files bodies under the wrong skill when one response calls two skills. The old rule is kept as a fallback for transcripts that have no `sourceToolUseID`.
2. **Normalise.** The first line, `Base directory for this skill: <path>`, holds a temporary directory and, for bundled skills, the Claude Code version, so the same text would hash differently on each run. It is removed, as is a trailing `ARGUMENTS: <args>` block when it matches the call's `args` (the call's input, not the skill), and trailing whitespace. The arguments format could not be checked against a real transcript yet. The rule only removes an exact match, so a body that doesn't end that way is unchanged.
3. **Hash.** The first 12 hex characters of the SHA-256 of what remains. That is enough to tell versions apart on one machine and short enough to fit in a status line.

The hash won't match `shasum SKILL.md`: Claude Code strips the frontmatter before loading, and bundled skills don't keep their `SKILL.md` on disk at all. That is deliberate. The version is defined by what the model read, which is the only thing that can explain a change in its behaviour.

## Output compatibility

The parity harness checks the Rust binary against the original Python script byte for byte. Skill versions are new information, so they go into new output (`ccstats skills`, a status line field) and the existing reports stay byte-identical. The Python script is not extended; it remains the reference for the output it already had.

## Measuring a version

The plan, in later changes:

- **Store bodies by hash** in `~/.claude/cache/ccstats/skills/<hash>.md`, so two versions can be diffed. A hash tells you *that* something changed; the diff tells you *what*.
- **Measure per load, not per session.** A session's cost mostly depends on its task. The unit is the turn the skill was loaded in: from the load to the next real user prompt. Per turn: cost, model calls, tool calls, tool errors and interruptions, plus the cost of keeping the body in context for the rest of the session.
- **Be honest about the data.** Two versions ran on different tasks, so this is an observational comparison, not an A/B test. Reports show the number of loads, the median and the spread, flag small samples, and don't print a bare percentage change.
