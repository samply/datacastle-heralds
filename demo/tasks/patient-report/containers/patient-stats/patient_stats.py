"""Cohort statistics from a FHIR Bundle of Patients.

Reads  /data/input/patients/*.json  (FHIR Bundles)
       /data/input/params/params.json
Writes /data/output/statistics.json

Counts below params.min_cell_size are suppressed (count = null) so that the
statistics cannot single out small groups.
"""

import json
import statistics
from collections import Counter
from datetime import date
from pathlib import Path

IN = Path("/data/input")
OUT = Path("/data/output")


def age_on(birth, ref):
    y, m, d = (int(x) for x in birth.split("-"))
    return ref.year - y - ((ref.month, ref.day) < (m, d))


def cells(counter, min_size):
    return [
        {"value": k, "count": n if n >= min_size else None, "suppressed": n < min_size}
        for k, n in sorted(counter.items(), key=lambda kv: (-kv[1], kv[0]))
    ]


def main():
    params = json.loads((IN / "params" / "params.json").read_text())
    ref = date.fromisoformat(params["reference_date"])
    min_size = int(params.get("min_cell_size", 1))

    patients = []
    for f in sorted((IN / "patients").glob("*.json")):
        bundle = json.loads(f.read_text())
        patients += [e["resource"] for e in bundle.get("entry", [])
                     if e.get("resource", {}).get("resourceType") == "Patient"]
    print(f"read {len(patients)} patients")

    ages = [age_on(p["birthDate"], ref) for p in patients if p.get("birthDate")]
    groups = []
    for g in params["age_groups"]:
        n = sum(g["min"] <= a <= g["max"] for a in ages)
        groups.append({"label": g["label"], "count": n if n >= min_size else None, "suppressed": n < min_size})

    result = {
        "reference_date": params["reference_date"],
        "min_cell_size": min_size,
        "n_patients": len(patients),
        "n_with_birth_date": len(ages),
        "age": {
            "mean": round(statistics.mean(ages), 1),
            "median": statistics.median(ages),
            "min": min(ages),
            "max": max(ages),
        } if ages else None,
        "age_groups": groups,
        "gender": cells(Counter(p.get("gender", "unknown") for p in patients), min_size),
        "city": cells(Counter((p.get("address") or [{}])[0].get("city", "unknown") for p in patients), min_size),
    }
    OUT.joinpath("statistics.json").write_text(json.dumps(result, indent=2, ensure_ascii=False))
    print(f"wrote statistics.json: {len(groups)} age groups, mean age {result['age']['mean'] if ages else '-'}")


if __name__ == "__main__":
    main()
