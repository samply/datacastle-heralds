"""Render statistics.json into report.pdf.

Reads  /data/input/statistics/statistics.json
       /data/input/params/params.json
Writes /data/output/report.pdf
"""

import json
from pathlib import Path

from reportlab.graphics.charts.barcharts import VerticalBarChart
from reportlab.graphics.shapes import Drawing
from reportlab.lib import colors
from reportlab.lib.pagesizes import A4
from reportlab.lib.styles import getSampleStyleSheet
from reportlab.lib.units import cm
from reportlab.platypus import Paragraph, SimpleDocTemplate, Spacer, Table, TableStyle

IN = Path("/data/input")
OUT = Path("/data/output")
STYLES = getSampleStyleSheet()
ACCENT = colors.HexColor("#3b5bdb")


def count_text(cell, min_size):
    return f"< {min_size}" if cell["suppressed"] else str(cell["count"])


def table(rows):
    t = Table(rows, hAlign="LEFT", colWidths=[6 * cm, 3 * cm])
    t.setStyle(TableStyle([
        ("FONTNAME", (0, 0), (-1, 0), "Helvetica-Bold"),
        ("LINEBELOW", (0, 0), (-1, 0), 0.6, colors.black),
        ("ALIGN", (1, 0), (1, -1), "RIGHT"),
        ("ROWBACKGROUNDS", (0, 1), (-1, -1), [colors.white, colors.HexColor("#f1f3f5")]),
    ]))
    return t


def age_chart(groups):
    d = Drawing(16 * cm, 6 * cm)
    chart = VerticalBarChart()
    chart.x, chart.y, chart.width, chart.height = 1 * cm, 0.8 * cm, 14 * cm, 4.8 * cm
    chart.data = [[g["count"] or 0 for g in groups]]
    chart.categoryAxis.categoryNames = [g["label"] for g in groups]
    chart.valueAxis.valueMin = 0
    chart.bars[0].fillColor = ACCENT
    chart.barLabelFormat = "%d"
    chart.barLabels.nudge = 7
    d.add(chart)
    return d


def main():
    stats = json.loads((IN / "statistics" / "statistics.json").read_text())
    params = json.loads((IN / "params" / "params.json").read_text())
    k = stats["min_cell_size"]
    age = stats["age"] or {}

    story = [
        Paragraph(params["report_title"], STYLES["Title"]),
        Paragraph(f"{params['institution']} · reference date {stats['reference_date']}", STYLES["Normal"]),
        Spacer(1, 14),
        Paragraph(f"<b>{stats['n_patients']}</b> patients · mean age <b>{age.get('mean', '–')}</b> · "
                  f"median {age.get('median', '–')} · range {age.get('min', '–')}–{age.get('max', '–')}",
                  STYLES["Normal"]),
        Spacer(1, 10),
        Paragraph("Age groups", STYLES["Heading2"]),
        age_chart(stats["age_groups"]),
        table([["Age group", "Patients"]] + [[g["label"], count_text(g, k)] for g in stats["age_groups"]]),
        Paragraph("Gender", STYLES["Heading2"]),
        table([["Gender", "Patients"]] + [[c["value"], count_text(c, k)] for c in stats["gender"]]),
        Paragraph("City of residence", STYLES["Heading2"]),
        table([["City", "Patients"]] + [[c["value"], count_text(c, k)] for c in stats["city"]]),
        Spacer(1, 16),
        Paragraph(f"Counts below {k} are suppressed. Computed in network-isolated containers by "
                  f"DataCastle Heralds; only this report leaves the castle.", STYLES["Italic"]),
    ]
    SimpleDocTemplate(str(OUT / "report.pdf"), pagesize=A4, title=params["report_title"]).build(story)
    print("wrote report.pdf")


if __name__ == "__main__":
    main()
