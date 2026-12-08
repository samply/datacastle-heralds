"""Render every FHIR Bundle JSON file found under the input dir to a PDF."""

import json
import sys
from pathlib import Path

from reportlab.lib.pagesizes import A4
from reportlab.lib.styles import getSampleStyleSheet
from reportlab.platypus import Paragraph, SimpleDocTemplate, Spacer, Table

STYLES = getSampleStyleSheet()


def text(codeable):
    if not codeable:
        return ""
    return codeable.get("text") or ", ".join(
        c.get("display", c.get("code", "")) for c in codeable.get("coding", [])
    )


def patient_name(p):
    n = (p.get("name") or [{}])[0]
    return " ".join(n.get("given", []) + [n.get("family", "")]).strip() or "Unknown"


def value(obs):
    if "valueQuantity" in obs:
        q = obs["valueQuantity"]
        return f"{q.get('value')} {q.get('unit', '')}".strip()
    for key in ("valueString", "valueBoolean", "valueInteger"):
        if key in obs:
            return str(obs[key])
    return text(obs.get("valueCodeableConcept"))


def render(bundle, out_path):
    resources = [e["resource"] for e in bundle.get("entry", []) if "resource" in e]
    by_type = {}
    for r in resources:
        by_type.setdefault(r.get("resourceType"), []).append(r)

    story = []
    for p in by_type.get("Patient", []):
        story += [
            Paragraph(f"Patient: {patient_name(p)}", STYLES["Title"]),
            Paragraph(f"ID: {p.get('id', '')} &nbsp; Gender: {p.get('gender', '')} &nbsp; "
                      f"Born: {p.get('birthDate', '')}", STYLES["Normal"]),
            Spacer(1, 12),
        ]

    conditions = by_type.get("Condition", [])
    if conditions:
        story.append(Paragraph("Conditions", STYLES["Heading2"]))
        rows = [["Condition", "Onset"]] + [
            [text(c.get("code")), c.get("onsetDateTime", "")] for c in conditions
        ]
        story += [Table(rows, hAlign="LEFT"), Spacer(1, 12)]

    observations = by_type.get("Observation", [])
    if observations:
        story.append(Paragraph("Observations", STYLES["Heading2"]))
        rows = [["Observation", "Value", "Date"]] + [
            [text(o.get("code")), value(o), o.get("effectiveDateTime", "")] for o in observations
        ]
        story.append(Table(rows, hAlign="LEFT"))

    if not story:
        story.append(Paragraph("No renderable resources found.", STYLES["Normal"]))
    SimpleDocTemplate(str(out_path), pagesize=A4).build(story)


def main(input_dir, output_dir):
    files = sorted(p for p in Path(input_dir).rglob("*.json") if p.is_file())
    if not files:
        sys.exit(f"no JSON files found under {input_dir}")
    for f in files:
        bundle = json.loads(f.read_text())
        if bundle.get("resourceType") != "Bundle":
            print(f"skipping {f}: not a Bundle")
            continue
        out = Path(output_dir) / f"{f.stem}.pdf"
        render(bundle, out)
        print(f"{f} -> {out}")


if __name__ == "__main__":
    main(*sys.argv[1:3])
