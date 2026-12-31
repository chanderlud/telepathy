"""Tests star_history.py against a stand-in for GitHub's API."""

import io
import json
import os
import re
import runpy
import tempfile
import unittest
import urllib.error
import urllib.parse
import xml.etree.ElementTree as ElementTree
from contextlib import redirect_stdout
from datetime import datetime, timedelta, timezone
from pathlib import Path
from unittest import mock

SCRIPT = Path(__file__).resolve().parents[1] / "star_history.py"
SVG = "{http://www.w3.org/2000/svg}"
FIRST_STAR = datetime(2025, 11, 20, 8, 30, tzinfo=timezone.utc)


class GitHub:
    """Serves the stargazers in pages, in the order they are given."""

    def __init__(self, stars):
        self.stars = stars
        self.requests = []

    def open(self, request):
        self.requests.append(request)
        address = urllib.parse.urlsplit(request.full_url)
        query = urllib.parse.parse_qs(address.query)
        page, size = int(query["page"][0]), int(query["per_page"][0])
        batch = self.stars[(page - 1) * size : page * size]
        return io.BytesIO(
            json.dumps([{"starred_at": f"{star:%Y-%m-%dT%H:%M:%SZ}"} for star in batch]).encode()
        )


def draw(stars, token="", opener=None):
    github = GitHub(stars)
    environment = {"GITHUB_REPOSITORY": "ingrid/søndag", "GITHUB_TOKEN": token}
    with (
        tempfile.TemporaryDirectory() as folder,
        mock.patch.dict(os.environ, environment),
        mock.patch("sys.argv", [str(SCRIPT), f"{folder}/new/charts"]),
        mock.patch("urllib.request.urlopen", opener or github.open),
        redirect_stdout(io.StringIO()) as printed,
    ):
        runpy.run_path(str(SCRIPT), run_name="__main__")
        charts = {path.name: path.read_text() for path in Path(folder, "new/charts").iterdir()}
    return github, charts, printed.getvalue()


def points(path):
    """The end of each segment of a path that starts with M."""
    segments = re.findall(r"[MLC]([^MLCZ]+)", path.get("d"))
    return [tuple(map(float, segment.split()[-1].split(","))) for segment in segments]


def controls(path):
    return [
        [tuple(map(float, point.split(","))) for point in segment.split()]
        for segment in re.findall(r"C([^MLCZ]+)", path.get("d"))
    ]


class StarHistoryTest(unittest.TestCase):
    def chart(self, stars):
        _, charts, _ = draw(stars)
        root = ElementTree.fromstring(charts["star-history-light.svg"])
        area, line = root.findall(f"{SVG}path")
        labels = [text.text for text in root.findall(f"{SVG}text")]
        return area, line, labels

    def test_every_page_is_read_with_the_token(self):
        stars = [FIRST_STAR + timedelta(hours=index) for index in range(250)]

        github, charts, printed = draw(stars, token="secret-ø")

        addresses = [request.full_url for request in github.requests]
        self.assertEqual(len(addresses), 4)
        self.assertTrue(addresses[0].startswith("https://api.github.com/repos/ingrid/søndag/"))
        self.assertEqual(
            {request.get_header("Authorization") for request in github.requests},
            {"Bearer secret-ø"},
        )
        self.assertEqual(
            {request.get_header("Accept") for request in github.requests},
            {"application/vnd.github.star+json"},
        )
        self.assertEqual(set(charts), {"star-history-light.svg", "star-history-dark.svg"})
        self.assertNotEqual(charts["star-history-light.svg"], charts["star-history-dark.svg"])
        self.assertIn(">250 stars<", charts["star-history-dark.svg"])
        self.assertTrue(printed.startswith("250 stars rendered to "))

    def test_no_token_sends_no_authorization(self):
        github, _, _ = draw([FIRST_STAR])
        self.assertIsNone(github.requests[0].get_header("Authorization"))

    def test_a_failed_request_writes_no_chart(self):
        def refuse(request):
            raise urllib.error.HTTPError(request.full_url, 403, "rate limit", {}, None)

        with self.assertRaises(urllib.error.HTTPError):
            draw([], opener=refuse)

    def test_curve_rises_from_the_first_star_to_the_last(self):
        # GitHub lists them by date, and the chart does not rely on it.
        stars = [FIRST_STAR + timedelta(days=day) for day in (400, 0, 3, 3, 90, 91, 92, 250)]

        area, line, labels = self.chart(stars)

        curve = points(line)
        self.assertEqual((curve[0][0], curve[-1][0]), (60, 770))
        self.assertEqual(curve, sorted(curve, key=lambda point: point[0]))
        heights = [y for _, y in curve]
        self.assertEqual(heights, sorted(heights, reverse=True))
        # Eight stars on an axis that ends at eight reach its top, and one its first tick.
        self.assertEqual((heights[0], heights[-1]), (310, 30))
        for start, (first, second, end) in zip(curve, controls(line)):
            for _, y in (first, second):
                self.assertTrue(end[1] <= y <= start[1], "the curve overshoots a point")
        self.assertEqual(points(area)[-2:], [(770, 350), (60, 350)])
        self.assertEqual(labels, ["0", "2", "4", "6", "8", "Jan 2026", "Jul 2026", "8 stars"])

    def test_axis_covers_any_number_of_stars(self):
        for count, top in ((1, 1), (5, 5), (6, 6), (11, 15), (51, 60), (101, 150), (1001, 1500)):
            with self.subTest(count=count):
                _, line, labels = self.chart(
                    [FIRST_STAR + timedelta(minutes=index) for index in range(count)]
                )
                ticks = [int(label) for label in labels[:-1]]
                self.assertEqual((ticks[0], ticks[-1]), (0, top))
                self.assertGreaterEqual(top, count)
                self.assertLessEqual(len(ticks), 7)
                self.assertTrue(all(30 <= y <= 350 for _, y in points(line)))

    def test_stars_of_one_moment_fill_the_area_below_the_line(self):
        for count in (1, 3):
            with self.subTest(count=count):
                area, line, _ = self.chart([FIRST_STAR] * count)
                self.assertEqual({y for _, y in points(line)}, {30})
                self.assertEqual(points(area)[-2:], [(770, 350), (60, 350)])

    def test_repository_without_stars_gets_an_empty_chart(self):
        _, charts, printed = draw([])

        root = ElementTree.fromstring(charts["star-history-light.svg"])
        self.assertEqual(root.findall(f"{SVG}path"), [])
        self.assertEqual([text.text for text in root.findall(f"{SVG}text")], ["0 stars"])
        self.assertTrue(printed.startswith("0 stars rendered to "))


if __name__ == "__main__":
    unittest.main()
