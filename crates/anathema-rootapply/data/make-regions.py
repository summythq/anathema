#!/usr/bin/env python3
"""Writes zones.tsv, countries.tsv and the installer's zone-aliases.tsv from the tz database (public domain):
zone.tab, iso3166.tab and tzdata.zi.

usage: make-regions.py /usr/share/zoneinfo
"""
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent

# The zone most people of a country with several live in; for the others it is the country's first in zone.tab.
MAIN = {
    "AR": "America/Argentina/Buenos_Aires", "AU": "Australia/Sydney", "BR": "America/Sao_Paulo",
    "CA": "America/Toronto", "CD": "Africa/Kinshasa", "CL": "America/Santiago", "CN": "Asia/Shanghai",
    "DE": "Europe/Berlin", "EC": "America/Guayaquil", "ES": "Europe/Madrid", "FM": "Pacific/Pohnpei",
    "GL": "America/Nuuk", "ID": "Asia/Jakarta", "KI": "Pacific/Tarawa", "KZ": "Asia/Almaty",
    "MH": "Pacific/Majuro", "MN": "Asia/Ulaanbaatar", "MX": "America/Mexico_City", "MY": "Asia/Kuala_Lumpur",
    "NZ": "Pacific/Auckland", "PF": "Pacific/Tahiti", "PG": "Pacific/Port_Moresby", "PS": "Asia/Hebron",
    "PT": "Europe/Lisbon", "RU": "Europe/Moscow", "UA": "Europe/Kyiv", "US": "America/New_York",
    "UZ": "Asia/Tashkent",
}
# Where people read the temperature in Fahrenheit and measure in feet and miles (CLDR's measurement data).
FAHRENHEIT = {"US", "PR", "GU", "VI", "AS", "MP", "UM", "BS", "BZ", "KY", "PW"}
US_UNITS = {"US", "PR", "GU", "VI", "AS", "MP", "UM", "LR", "MM"}
# Names as people say them, where the tz database has another.
NAMES = {
    "GB": "United Kingdom", "KR": "South Korea", "KP": "North Korea", "CD": "Congo (Kinshasa)",
    "CG": "Congo (Brazzaville)", "MM": "Myanmar", "US": "United States", "WS": "Samoa", "AS": "American Samoa",
}


def rows(path):
    return [l.split("\t") for l in path.read_text(encoding="utf-8").splitlines() if l and not l.startswith("#")]


def main():
    tz = Path(sys.argv[1])
    zones = {}
    for r in rows(tz / "zone.tab"):
        zones.setdefault(r[0], []).append(r[2])
    names = {r[0]: r[1] for r in rows(tz / "iso3166.tab")}
    countries = []
    for code, own in zones.items():
        if code == "AQ":
            continue
        best = MAIN.get(code, own[0])
        assert best in own, (code, best, own)
        countries.append((NAMES.get(code, names[code]), code, best))
    countries.sort()
    pairs = sorted((z, c) for c, own in zones.items() if c != "AQ" for z in own)
    (HERE / "zones.tsv").write_text(
        "# time zone, country (from the tz database's zone.tab, by make-regions.py)\n"
        + "".join(f"{z}\t{c}\n" for z, c in pairs), encoding="utf-8")
    units = lambda c: "us" if c in US_UNITS else "uk" if c == "GB" else "metric"
    (HERE / "countries.tsv").write_text(
        "# country, name, temperature (C or F), units (metric, us, uk), main time zone (by make-regions.py)\n"
        + "".join(f"{c}\t{n}\t{'F' if c in FAHRENHEIT else 'C'}\t{units(c)}\t{z}\n" for n, c, z in countries),
        encoding="utf-8")
    # older names of the same places ("Asia/Calcutta", "US/Pacific"): a Linux system may still use one
    known = {z for z, _ in pairs}
    links = [l.split() for l in (tz / "tzdata.zi").read_text(encoding="utf-8").splitlines() if l.startswith("L ")]
    aliases = sorted((alias, to) for _, to, alias in links if alias not in known and to in known)
    (HERE / "../../../tools/m27/gui/installer/assets/zone-aliases.tsv").resolve().write_text(
        "# another name of a time zone, the name in zones.tsv (tzdata.zi, by make-regions.py)\n"
        + "".join(f"{a}\t{b}\n" for a, b in aliases), encoding="utf-8")


main()
