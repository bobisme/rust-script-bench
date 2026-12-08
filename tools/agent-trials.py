#!/usr/bin/env python3
"""Collect and score independent first attempts from a headless agent."""

import argparse
from concurrent.futures import ThreadPoolExecutor, as_completed
from datetime import datetime, timezone
import hashlib
from itertools import product
import json
import os
from pathlib import Path
import random
import re
import subprocess
import tempfile
import time


ROOT = Path(__file__).resolve().parents[1]
TASKS = ("inventory", "moving-window", "host-filter")
AVAILABLE_TASKS = (*TASKS, "transfer-ledger", "worker-departure", "snapshot-migration", "package-api-migration", "stream-alerts")
PACKAGE_LANGUAGES = ("lua-engines", "starlark")
ENGINES = {
    "scheme-engines": ("steel", "guile", "chez", "stak", "bobs-scheme"),
    "lua-engines": ("lua", "luajit"),
    "starlark": ("starlark",),
    "wren": ("wren",),
    "quickjs": ("quickjs",),
    "rhai": ("rhai",),
    "rune": ("rune",),
}
CODEX = [
    "codex", "exec", "--json", "--ephemeral", "--ignore-user-config",
    "--ignore-rules", "--skip-git-repo-check", "--sandbox", "read-only",
    "-c", 'model_reasoning_effort="medium"', "-c", "project_doc_max_bytes=0",
    "-c", 'web_search="disabled"', "-c", 'approval_policy="never"',
    "-c", "suppress_unstable_features_warning=true",
    "--disable", "shell_tool", "--disable", "unified_exec",
    "--disable", "apps", "--disable", "plugins", "--disable", "hooks",
    "--disable", "multi_agent", "--disable", "multi_agent_v2",
    "--disable", "skill_search", "--enable", "skip_host_skill_discovery",
]
CLAUDE = [
    "claude", "--print", "--output-format", "stream-json", "--verbose",
    "--tools", "", "--strict-mcp-config", "--safe-mode", "--disable-slash-commands",
    "--no-session-persistence", "--max-turns", "1",
]
SANDBOX = [
    "prlimit", "--core=0", "--", "bwrap", "--unshare-all", "--die-with-parent",
    "--new-session", "--clearenv",
    "--setenv", "PATH", "/usr/bin", "--ro-bind", "/usr", "/usr",
    "--symlink", "usr/lib", "/lib", "--symlink", "usr/lib", "/lib64",
    "--dev", "/dev", "--proc", "/proc", "--tmpfs", "/tmp", "--chdir", "/tmp",
]
GENERATION_TIMEOUT = 120
SCORING_TIMEOUT = 120


def adapter_path(engine):
    binary = "scheme" if engine == "steel" else engine
    return ROOT / "target" / "release" / f"script-bench-{binary}"


def grading_command(engine):
    command = [*SANDBOX, "--ro-bind", str(adapter_path(engine)), "/adapter"]
    if engine == "steel":
        command += ["--dir", "/tmp/steel", "--setenv", "STEEL_HOME", "/tmp/steel"]
    if engine == "chez":
        boot_dir = Path(os.environ.get("CHEZ_SCHEME_DIR", ROOT / "target" / "chez")).resolve()
        for name in ("petite.boot", "scheme.boot"):
            boot = str(boot_dir / name)
            command += ["--ro-bind", boot, boot]
    return command


def timestamp():
    return datetime.now(timezone.utc).isoformat(timespec="milliseconds")


def run(command, timeout, **kwargs):
    started = timestamp()
    start = time.monotonic()
    try:
        result = subprocess.run(
            command, capture_output=True, text=True, errors="replace",
            timeout=timeout, **kwargs,
        )
        stdout, stderr, returncode = result.stdout, result.stderr, result.returncode
    except subprocess.TimeoutExpired as exc:
        stdout = (exc.stdout or b"").decode(errors="replace")
        stderr = (exc.stderr or b"").decode(errors="replace")
        returncode = None
    return {
        "started": started, "seconds": round(time.monotonic() - start, 3),
        "returncode": returncode, "stdout": stdout, "stderr": stderr,
    }


def codex_turn(events, returncode):
    items = [event["item"] for event in events if event["type"] == "item.completed"]
    messages = [item["text"] for item in items if item["type"] == "agent_message"]
    tools = [item["type"] for item in items if item["type"] not in {
        "agent_message", "reasoning", "error",
    }]
    finished = next((e for e in events if e["type"] == "turn.completed"), None)
    if not (messages or tools or finished):
        return None
    thread = next(e["thread_id"] for e in events if e["type"] == "thread.started")
    status = "completed" if finished and returncode == 0 else "incomplete"
    return {
        "status": "tool_used" if tools else status,
        "response": messages[-1] if messages else "",
        "usage": finished["usage"] if finished else None,
        "thread_id": thread,
    }


def claude_turn(events, returncode):
    result = next((e for e in events if e["type"] == "result"), {})
    init = next((e for e in events if e["type"] == "system" and e["subtype"] == "init"), {})
    messages = [e["message"] for e in events if e["type"] == "assistant" and not e.get("error")]
    blocks = [block for message in messages for block in message["content"]]
    completed = result.get("subtype") == "success" and returncode == 0
    if not (blocks or completed):
        return None
    tools = [b for b in blocks if b["type"] in {"tool_use", "server_tool_use"}]
    status = "completed" if completed else "incomplete"
    if tools or init.get("tools") or init.get("mcp_servers"):
        status = "tool_used"
    text = "".join(b["text"] for b in blocks if b["type"] == "text")
    return {
        "status": status,
        "response": result.get("result", text),
        "usage": result.get("usage"),
        "thread_id": result.get("session_id", init.get("session_id")),
        "reported_model": init.get("model"),
        "model_usage": result.get("modelUsage"),
    }


def collect(trial, prompt, model, cli):
    attempts = []
    for retry in range(3):
        with tempfile.TemporaryDirectory(prefix="script-bench-agent-") as directory:
            if cli == "claude":
                log = run(
                    [*CLAUDE, "--model", model, prompt],
                    GENERATION_TIMEOUT, stdin=subprocess.DEVNULL, cwd=directory,
                )
            else:
                log = run(
                    [*CODEX, "--model", model, "--cd", directory, "-"],
                    GENERATION_TIMEOUT, input=prompt, cwd=directory,
                )
        attempts.append(log)
        events = [json.loads(line) for line in log["stdout"].splitlines() if line]
        parse_turn = claude_turn if cli == "claude" else codex_turn
        turn = parse_turn(events, log["returncode"])
        if turn is not None:
            response = turn["response"]
            fenced = re.fullmatch(r"```[^\n`]*\n(.*?)\n```", response.strip(), re.S)
            source = fenced[1] if fenced else response
            if turn["status"] == "completed" and not source.strip():
                turn["status"] = "no_submission"
            return {
                **trial, **turn, "attempts": attempts,
                "source": source, "unwrapped_fence": fenced is not None,
            }
        if retry < 2:
            time.sleep(2 ** retry)
    return {**trial, "status": "transport_failure", "attempts": attempts}


def grade(record, public=False):
    grades = []
    for engine in record.get("score_engines", ENGINES[record["language"]]):
        if record["status"] != "completed":
            grades.append({
                "id": record["id"], "engine": engine, "task": record["task"],
                "status": record["status"],
            })
            continue
        with tempfile.TemporaryDirectory(prefix="script-bench-grade-") as directory:
            source = Path(directory) / "submission"
            source.write_text(record["source"])
            log = run([
                *grading_command(engine), "--ro-bind", str(source), "/submission", "--",
                "/adapter", "score", record["task"], "/submission", "--json",
                *(["--public"] if public else []),
            ], SCORING_TIMEOUT)
        row = {"id": record["id"], "engine": engine, "task": record["task"]}
        try:
            score = json.loads(log["stdout"])
            assert log["returncode"] == 0 and score["adapter"] == engine
            assert score["cases"] == ("public" if public else "held-back")
            assert score["total"] == (4 if public else 27)
        except (ValueError, KeyError, TypeError, AssertionError):
            grades.append({**row, "status": "grader_failed", "log": log})
        else:
            grades.append({**row, "status": "graded", "score": score})
    return grades


def write_row(stream, row):
    stream.write(json.dumps(row, ensure_ascii=False) + "\n")
    stream.flush()


def read_rows(path):
    return [json.loads(line) for line in path.read_text().splitlines()]


def collect_trials(archive, trials, jobs):
    collected = {}
    with (archive / "responses.jsonl").open("x") as stream:
        with ThreadPoolExecutor(max_workers=jobs) as executor:
            pending = [executor.submit(collect, trial, prompt, model, cli)
                       for trial, prompt, model, cli in trials]
            for future in as_completed(pending):
                record = future.result()
                collected[record["id"]] = record
                write_row(stream, record)
                print(f"Generated {len(collected)}/{len(pending)} {record['id']}: {record['status']}", flush=True)
    return [collected[trial["id"]] for trial, _, _, _ in trials]


def saved_engines(language, grader_hashes):
    engines = [engine for engine in ENGINES[language] if engine in grader_hashes]
    if not engines:
        raise ValueError(f"archive has no graders for {language}")
    return engines


def repair(archive, parents, grading_metadata, jobs):
    candidates = []
    for parent in parents:
        metadata = json.loads((parent / "metadata.json").read_text())
        saved_hashes = metadata["grader_sha256"]
        if any(grading_metadata["grader_sha256"].get(e) != h for e, h in saved_hashes.items()):
            raise ValueError(f"grader binaries differ from {parent}")
        model, cli = metadata["model"], metadata.get("cli", "codex")
        failed = {row["id"] for row in read_rows(parent / "scores.jsonl")
                  if row["status"] == "graded" and not row["score"]["all_passed"]}
        prompts = {(p["language"], p["task"]): p["text"] for p in metadata["prompts"]}
        for row in read_rows(parent / "responses.jsonl"):
            if row["id"] not in failed:
                continue
            trial = {
                "id": f"{parent.name}/{row['id']}", "original_id": row["id"],
                "parent": str(parent), "language": row["language"], "task": row["task"],
                "model": model, "cli": cli,
                "score_engines": saved_engines(row["language"], saved_hashes),
            }
            initial = {**row, "score_engines": trial["score_engines"]}
            candidates.append((trial, initial, prompts[row["language"], row["task"]]))
    random.Random(20261202).shuffle(candidates)
    archive.mkdir(parents=True)
    trials = []
    with (archive / "public-feedback.jsonl").open("x") as stream:
        with ThreadPoolExecutor(max_workers=jobs) as executor:
            reports = executor.map(lambda entry: grade(entry[1], public=True), candidates)
            for (trial, initial, task_prompt), report in zip(candidates, reports):
                if any(row["status"] != "graded" for row in report):
                    raise RuntimeError(f"missing public grade for {trial['id']}")
                feedback = [
                    {"engine": row["engine"], "passed": row["score"]["passed"],
                     "total": row["score"]["total"],
                     "failures": [case for case in row["score"]["results"] if case["status"] != "pass"]}
                    for row in report
                ]
                prompt = (
                    "Revise your previous answer once. Return only the complete revised source code.\n\n"
                    f"Original task:\n{task_prompt}\n"
                    f"Your previous answer, as source:\n{initial['source']}\n\n"
                    f"Public example results only:\n{json.dumps(feedback, ensure_ascii=False, indent=2)}\n\n"
                    "Review your script against the full task specification and the public results."
                )
                write_row(stream, {**trial, "feedback": feedback, "prompt": prompt})
                trials.append((trial, prompt, trial["model"], trial["cli"]))
    (archive / "metadata.json").write_text(json.dumps({
        "started": timestamp(), "condition": "one repair", "parents": [str(p) for p in parents],
        "generation_jobs": jobs, "generation_timeout_seconds": GENERATION_TIMEOUT,
        "max_transport_attempts": 3, **grading_metadata, "trial_count": len(trials),
    }, indent=2) + "\n")
    print(f"Prepared public feedback for {len(trials)} repairs", flush=True)
    score_trials(archive, collect_trials(archive, trials, jobs), jobs)


def score_trials(archive, records, jobs):
    grade_count = 0
    with (archive / "scores.jsonl").open("x") as stream:
        with ThreadPoolExecutor(max_workers=jobs) as executor:
            pending = [executor.submit(grade, record) for record in records]
            for future in as_completed(pending):
                for row in future.result():
                    write_row(stream, row)
                    grade_count += 1
                    status = row["status"]
                    if status == "graded":
                        score = row["score"]
                        status = f"{score['passed']}/{score['total']}"
                    print(f"Graded {grade_count} {row['id']} {row['engine']}: {status}", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    action = parser.add_mutually_exclusive_group(required=True)
    action.add_argument("--model")
    action.add_argument("--score-only", action="store_true", help="Grade archived responses")
    action.add_argument("--repair-from", type=Path, nargs="+", help="Repair failed first attempts")
    parser.add_argument("--cli", choices=("codex", "claude"), default="codex")
    parser.add_argument("--language", action="append", choices=ENGINES,
                        help="Select a language or engine family. Defaults to all languages.")
    parser.add_argument("--task", action="append", choices=AVAILABLE_TASKS,
                        help="Select a task. Defaults to the three starter tasks.")
    parser.add_argument("--repeats", type=int, default=10)
    parser.add_argument("--jobs", type=int, default=8)
    args = parser.parse_args()
    if args.repeats < 1 or args.jobs < 1:
        parser.error("repeats and jobs must be positive")
    if (args.archive / "scores.jsonl").exists():
        parser.error("scores.jsonl already exists")
    pairs = [
        (language, task)
        for language, task in product(args.language or ENGINES, args.task or TASKS)
        if task != "package-api-migration" or language in PACKAGE_LANGUAGES
    ]
    if args.model and not pairs:
        parser.error("package-api-migration supports lua-engines and starlark")
    parents = args.repair_from or ([args.archive] if args.score_only else [])
    if parents:
        engines = dict.fromkeys(
            engine
            for parent in parents
            for engine in json.loads((parent / "metadata.json").read_text())["grader_sha256"]
        )
    else:
        engines = dict.fromkeys(engine for language, _ in pairs for engine in ENGINES[language])
    hashes = {}
    commands = {}
    for engine in engines:
        binary = adapter_path(engine)
        commands[engine] = grading_command(engine)
        subprocess.run([
            *commands[engine], "--", "/adapter", "bench", "--workload", "dispatch",
            "--samples", "1", "--warmup-batches", "0",
        ], stdout=subprocess.DEVNULL, check=True, timeout=SCORING_TIMEOUT)
        hashes[engine] = hashlib.sha256(binary.read_bytes()).hexdigest()

    metadata_path = args.archive / "metadata.json"
    grading_metadata = {
        "scoring_timeout_seconds": SCORING_TIMEOUT, "scoring_commands": commands,
        "grader_sha256": hashes, "grading_jobs": args.jobs,
    }
    if args.repair_from:
        repair(args.archive, args.repair_from, grading_metadata, args.jobs)
        return
    if args.score_only:
        metadata = json.loads(metadata_path.read_text())
        saved_hashes = metadata["grader_sha256"]
        if any(hashes.get(e) != h for e, h in saved_hashes.items()):
            parser.error("grader binaries differ from the archived hashes")
        collected = {
            row["id"]: row
            for row in map(json.loads, (args.archive / "responses.jsonl").read_text().splitlines())
        }
        records = [collected[trial["id"]] for trial in metadata["schedule"]]
        records = [
            {**row, "score_engines": saved_engines(row["language"], saved_hashes)}
            for row in records
        ]
        metadata.update(scoring_timeout_seconds=SCORING_TIMEOUT, grading_jobs=args.jobs)
        metadata["scoring_commands"] = {e: commands[e] for e in saved_hashes}
        metadata.pop("scoring_sandbox", None)
        metadata_path.write_text(json.dumps(metadata, indent=2) + "\n")
        score_trials(args.archive, records, args.jobs)
        return

    prompts = {
        (language, task): subprocess.check_output(
            [ROOT / "script-bench", language, "prompt", task], cwd=ROOT, text=True,
        )
        for language, task in pairs
    }
    seed = 20261202
    rng = random.Random(seed)
    schedule = []
    for repeat in range(1, args.repeats + 1):
        round_order = list(prompts)
        rng.shuffle(round_order)
        for language, task in round_order:
            schedule.append({
                "id": f"{language}/{task}/{repeat:02d}",
                "language": language, "task": task, "repeat": repeat,
            })
    args.archive.mkdir(parents=True)
    command = ([*CLAUDE, "--model", args.model, "<prompt>"] if args.cli == "claude"
               else [*CODEX, "--model", args.model, "--cd", "<empty directory>", "-"])
    metadata_path.write_text(json.dumps({
        "started": timestamp(), "model": args.model,
        "cli": args.cli,
        f"{args.cli}_version": subprocess.check_output([args.cli, "--version"], text=True).strip(),
        f"{args.cli}_command": command,
        "generation_timeout_seconds": GENERATION_TIMEOUT, "max_transport_attempts": 3,
        **grading_metadata, "repeats": args.repeats, "generation_jobs": args.jobs,
        "schedule_seed": seed, "schedule": schedule,
        "prompts": [
            {"language": language, "task": task, "text": prompt}
            for (language, task), prompt in prompts.items()
        ],
    }, indent=2) + "\n")

    trials = [(trial, prompts[trial["language"], trial["task"]], args.model, args.cli)
              for trial in schedule]
    score_trials(args.archive, collect_trials(args.archive, trials, args.jobs), args.jobs)


if __name__ == "__main__":
    main()
