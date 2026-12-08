"""Print a FHIR transaction Bundle with synthetic patients (deterministic).

Uses PUT with fixed ids, so loading it twice does not create duplicates.
Usage: python3 generate.py [count]
"""

import json
import random
import sys

GIVEN = {
    "female": ["Anna", "Lena", "Marie", "Sophie", "Emma", "Hannah", "Lea", "Mia", "Clara", "Ida"],
    "male": ["Paul", "Jonas", "Felix", "Lukas", "Max", "Leon", "Elias", "Noah", "Emil", "Ben"],
}
FAMILY = ["Müller", "Schmidt", "Schneider", "Fischer", "Weber", "Meyer", "Wagner", "Becker", "Schulz", "Hoffmann"]
CITIES = ["Heidelberg", "Frankfurt am Main", "Mannheim", "Mainz", "Darmstadt", "Karlsruhe"]


def patient(i, rng):
    gender = rng.choices(["female", "male", "other"], weights=[49, 49, 2])[0]
    given = rng.choice(GIVEN.get(gender, GIVEN["female"] + GIVEN["male"]))
    age = min(int(rng.gauss(52, 21)), 99)
    birth = f"{2026 - max(age, 0)}-{rng.randint(1, 12):02d}-{rng.randint(1, 28):02d}"
    pid = f"demo-{i:03d}"
    return {
        "fullUrl": f"Patient/{pid}",
        "resource": {
            "resourceType": "Patient",
            "id": pid,
            "meta": {"tag": [{"system": "https://datacastle.example/tags", "code": "synthetic"}]},
            "name": [{"family": rng.choice(FAMILY), "given": [given]}],
            "gender": gender,
            "birthDate": birth,
            "address": [{"city": rng.choice(CITIES), "country": "DE"}],
        },
        "request": {"method": "PUT", "url": f"Patient/{pid}"},
    }


def main():
    count = int(sys.argv[1]) if len(sys.argv) > 1 else 150
    rng = random.Random(4711)
    bundle = {"resourceType": "Bundle", "type": "transaction",
              "entry": [patient(i, rng) for i in range(1, count + 1)]}
    json.dump(bundle, sys.stdout, ensure_ascii=False)


if __name__ == "__main__":
    main()
