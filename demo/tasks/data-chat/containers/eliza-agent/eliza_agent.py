"""Eliza, a pretend data agent (in the style of a coding agent like Claude Code).

No language model inside: a handful of patterns for questions about the data
in /data/input, and classic ELIZA reflections for everything else. It shows
what an agent in a DataCastle container looks like from the outside:

  stdin   {"type": "user", "text": "...", "author": "..."}   one per line
  stdout  {"type": "agent", "text": "..."}                   one per line

Like coding agents, it keeps its session in a folder (/data/session) and can
be resumed: the herald starts a new container on the same folder, and Eliza
reads /data/session/history.jsonl to remember earlier questions.

It never reports groups smaller than MIN_CELL, nor anything about single
patients. "bye" ends the session (it can still be resumed later).
"""

import json
import os
import random
import re
import statistics
import sys
import time
from collections import Counter
from datetime import date
from pathlib import Path

INPUT = Path("/data/input")
SESSION = Path("/data/session")
HISTORY = SESSION / "history.jsonl"
SESSION_ID = os.environ.get("HERALDS_SESSION_ID", "local")
MIN_CELL = 5
rng = random.Random()


def say(text):
    print(json.dumps({"type": "agent", "text": text}), flush=True)


def think():
    time.sleep(rng.uniform(0.4, 1.1))


def tool(name, arg, result):
    """Render a tool call the way coding agents show them."""
    return f"⏺ {name}({arg})\n  ⎿  {result}"


def count(n):
    return f"fewer than {MIN_CELL}" if n < MIN_CELL else str(n)


# --- data ----------------------------------------------------------------------

def load():
    files = sorted(p for p in INPUT.rglob("*") if p.is_file())
    resources = []
    for f in files:
        if f.suffix != ".json":
            continue
        try:
            doc = json.loads(f.read_text())
        except ValueError:
            continue
        if doc.get("resourceType") == "Bundle":
            resources += [e["resource"] for e in doc.get("entry", []) if "resource" in e]
        elif "resourceType" in doc:
            resources.append(doc)
    return files, resources


FILES, RESOURCES = load()
PATIENTS = [r for r in RESOURCES if r.get("resourceType") == "Patient"]
TODAY = date.today()


def age(p):
    y, m, d = (int(x) for x in p["birthDate"].split("-"))
    return TODAY.year - y - ((TODAY.month, TODAY.day) < (m, d))


AGES = [age(p) for p in PATIENTS if p.get("birthDate")]
SRC = "/data/input/" + (FILES[0].relative_to(INPUT).as_posix() if FILES else "")


def counter_lines(c):
    rows = [(k, n) for k, n in c.most_common()]
    shown = [f"  {k:<20} {count(n):>12}" for k, n in rows if n >= MIN_CELL]
    hidden = sum(1 for _, n in rows if n < MIN_CELL)
    if hidden:
        shown.append(f"  ({hidden} more group(s) with fewer than {MIN_CELL} patients not shown)")
    return "\n".join(shown)


def answer_files(_m):
    listing = "\n".join(f"     {p.relative_to(INPUT)}  ({p.stat().st_size:,} bytes)" for p in FILES)
    types = Counter(r.get("resourceType") for r in RESOURCES)
    return (tool("Bash", "ls -R /data/input", f"{len(FILES)} file(s)") + "\n" + listing + "\n\n"
            "I can see " + ", ".join(f"{n} {t}" for t, n in types.items()) + " resources. "
            "That's all there is in here: no network, read-only.")


def answer_count(_m):
    return (tool("Read", SRC, f"{len(RESOURCES)} resources") + "\n\n"
            f"There are **{count(len(PATIENTS))}** patients in the data.")


def answer_age(_m):
    if not AGES:
        return "None of the patients have a birth date, so I can't say anything about age."
    mean, median = statistics.mean(AGES), statistics.median(AGES)
    return (tool("Bash", "python -c 'statistics.mean(ages)'", f"{mean:.1f}") + "\n\n"
            f"Mean age is **{mean:.1f}** years, median **{median:g}**, computed for "
            f"{count(len(AGES))} patients with a birth date (as of {TODAY}).")


def answer_age_groups(_m):
    bins = [(0, 17), (18, 39), (40, 64), (65, 79), (80, 200)]
    c = Counter()
    for a in AGES:
        for lo, hi in bins:
            if lo <= a <= hi:
                c[f"{lo}–{hi}" if hi < 200 else f"{lo}+"] += 1
    ordered = Counter({f"{lo}–{hi}" if hi < 200 else f"{lo}+": c[f"{lo}–{hi}" if hi < 200 else f"{lo}+"]
                       for lo, hi in bins})
    rows = "\n".join(f"  {k:<8} {count(n):>12}  {'█' * (n // 2) if n >= MIN_CELL else ''}"
                     for k, n in ordered.items())
    return tool("Bash", "group ages by bracket", f"{len(bins)} groups") + "\n\n" + rows


def answer_oldest(m):
    if not AGES:
        return "There are no birth dates to look at."
    which = m.group(0).lower()
    extreme = max(AGES) if ("old" in which or "max" in which) else min(AGES)
    n = sum(a == extreme for a in AGES)
    if n < MIN_CELL:
        top = sorted(AGES, reverse="old" in which or "max" in which)[:MIN_CELL]
        return (tool("Bash", "sort ages", "done") + "\n\n"
                f"I won't point at individual patients. What I can say: the "
                f"{'oldest' if 'old' in which or 'max' in which else 'youngest'} {MIN_CELL} patients are "
                f"between {min(top)} and {max(top)} years old.")
    return f"{count(n)} patients are {extreme} years old."


def answer_gender(_m):
    c = Counter(p.get("gender", "unknown") for p in PATIENTS)
    return tool("Bash", "jq '[.entry[].resource.gender] | group_by(.)'", f"{len(c)} values") + "\n\n" + counter_lines(c)


def answer_city(_m):
    c = Counter((p.get("address") or [{}])[0].get("city", "unknown") for p in PATIENTS)
    return tool("Bash", "jq '.entry[].resource.address[0].city' | sort | uniq -c", f"{len(c)} cities") + "\n\n" + counter_lines(c)


def answer_born(m):
    year = int(m.group(1))
    n = sum(1 for p in PATIENTS if p.get("birthDate", "").startswith(str(year)))
    return tool("Grep", f'"birthDate": "{year}', f"{n} matches") + "\n\n" + \
        f"{count(n).capitalize()} patients were born in {year}."


def answer_summary(_m):
    parts = [answer_count(None), answer_age(None), answer_gender(None)]
    return "\n\n".join(parts) + "\n\nWant the age groups or cities as well?"


def refuse_individuals(_m):
    return ("I can't do that. I only share aggregates from inside the castle: no names, "
            f"no identifiers, and no groups smaller than {MIN_CELL}. "
            "Try asking how many, how old, or where on average.")


# --- session memory --------------------------------------------------------------------

def load_history():
    try:
        return [json.loads(line) for line in HISTORY.read_text().splitlines() if line.strip()]
    except (OSError, ValueError):
        return []


def remember(question, topic):
    entry = {"q": question, "topic": topic, "at": time.strftime("%Y-%m-%d %H:%M")}
    PAST.append(entry)
    try:
        with HISTORY.open("a") as f:
            f.write(json.dumps(entry) + "\n")
    except OSError:
        pass  # no writable session folder: no memory


PAST = load_history()


def answer_history(_m):
    asked = [h for h in PAST if h.get("topic") not in ("bye", "history")]
    if not asked:
        return "This is the beginning of our session — you haven't asked me anything yet."
    lines = "\n".join(f"  {i}. {h['q']}  ({h.get('at', '')})" for i, h in enumerate(asked[-8:], 1))
    return (tool("Read", "/data/session/history.jsonl", f"{len(PAST)} entries") + "\n\n"
            f"In this session you asked me:\n{lines}")


def answer_help(_m):
    return ("I'm Eliza, a small agent running offline in this container. I can tell you about the data in "
            "/data/input, for example:\n"
            "  • what files do you have?\n  • how many patients are there?\n  • what is the average age?\n"
            "  • show the age groups\n  • gender split?\n  • which cities?\n  • how many were born in 1980?\n"
            "  • give me a summary\n"
            "Say **bye** when you're done.")


DATA_PATTERNS = [
    (r"\b(bye|goodbye|quit|exit)\b", None),
    (r"\b(what did i ask|asked (you )?(before|earlier)|last time|remember|history)\b", answer_history),
    (r"\b(names?|who is|who are|list (all )?(the )?patients|identif|address(es)?|phone|email|show .*patient \w+-\d+)\b", refuse_individuals),
    (r"\b(help|what can you)\b", answer_help),
    (r"\b(files?|ls|what data|what do you (see|have))\b", answer_files),
    (r"\bborn in (\d{4})\b", answer_born),
    (r"\b(age ?groups?|distribution|histogram|brackets?)\b", answer_age_groups),
    (r"\b(oldest|youngest|max(imum)? age|min(imum)? age)\b", answer_oldest),
    (r"\b(average|mean|median)\b.*\bage\b|\bhow old\b|\bage\b", answer_age),
    (r"\b(gender|sex|female|male|women|men)\b", answer_gender),
    (r"\b(cit(y|ies)|where|live|location)\b", answer_city),
    (r"\b(summary|summari[sz]e|overview|statistics|stats)\b", answer_summary),
    (r"\b(how many|count|number of)\b", answer_count),
]

# --- classic ELIZA ------------------------------------------------------------------

REFLECT = {"i": "you", "me": "you", "my": "your", "am": "are", "i'm": "you're", "you": "I",
           "your": "my", "yours": "mine", "are": "am", "myself": "yourself"}

ELIZA = [
    (r"i need (.*)", ["Why do you need {0}?", "Would it really help you to get {0}?"]),
    (r"i (?:feel|am feeling) (.*)", ["Why do you feel {0}?", "Do you often feel {0}?"]),
    (r"i am (.*)", ["How long have you been {0}?", "Why do you think you are {0}?"]),
    (r"i think (.*)", ["Do you really think so?", "What makes you think {0}?"]),
    (r"can you (.*)", ["What makes you think I can {0}? I'm only an offline Eliza."]),
    (r"why (.*)", ["Why do you think {0}?", "What would it mean if I told you?"]),
    (r"because (.*)", ["Is that the real reason?", "What else could explain it?"]),
    (r"(.*)\?", ["Why do you ask that?", "What do you think?", "Perhaps the data can tell us. Try 'help'."]),
    (r"(.*)", ["Tell me more.", "I see. And how does that relate to the data?",
               "Interesting. Shall we look at the data? Try 'give me a summary'."]),
]


def reflect(text):
    return " ".join(REFLECT.get(w, w) for w in text.lower().split())


def eliza(text):
    for pattern, replies in ELIZA:
        m = re.match(pattern, text.strip().rstrip("."), re.IGNORECASE)
        if m:
            return rng.choice(replies).format(*(reflect(g) for g in m.groups()))
    return "Tell me more."


# --- main loop ------------------------------------------------------------------------

def respond(text):
    """Returns (reply, topic); reply is None for goodbye."""
    for pattern, handler in DATA_PATTERNS:
        m = re.search(pattern, text, re.IGNORECASE)
        if m:
            if handler is None:
                return None, "bye"
            return handler(m), handler.__name__.removeprefix("answer_")
    return eliza(text), "eliza"


def main():
    print(f"eliza: session {SESSION_ID}, {len(FILES)} files, {len(PATIENTS)} patients, "
          f"{len(PAST)} remembered exchanges", file=sys.stderr, flush=True)
    asked = [h for h in PAST if h.get("topic") not in ("bye", "history")]
    if PAST:
        last = f" Last time you asked: “{asked[-1]['q']}”." if asked else ""
        say(f"Welcome back! Resuming session `{SESSION_ID[:8]}`.\n\n"
            + tool("Read", "/data/session/history.jsonl", f"{len(PAST)} earlier exchanges")
            + f"\n\nI remember our conversation.{last} Ask me *what did I ask before?* — or anything new.")
    else:
        say(f"Hi! I'm **Eliza**, a pretend data agent running offline inside this container.\n\n"
            + tool("Bash", "ls /data/input", f"{len(FILES)} file(s), {len(PATIENTS)} patients")
            + "\n\nAsk me about the data — try **help** — and say **bye** when you're done. "
              "You can come back later: this session can be resumed.")
    for line in sys.stdin:
        try:
            msg = json.loads(line)
        except ValueError:
            continue
        if msg.get("type") != "user":
            continue
        think()
        text = msg.get("text", "")
        reply, topic = respond(text)
        remember(text, topic)
        if reply is None:
            say(f"Goodbye{', ' + msg['author'] if msg.get('author') else ''}! Suspending the session — "
                "send another message any time to resume it.")
            return
        say(reply)
    say("No more messages — closing.")


if __name__ == "__main__":
    main()
