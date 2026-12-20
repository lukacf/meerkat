"""Check the live workbook verifiers without making model calls."""
import hashlib
import unittest

from live_departures import check_initial_suggestions
from live_public_read import guided_selection, recommended_listing
from report import mentions_article, verify_departures


class RegistryReview(unittest.TestCase):
    name = "org.example/rail"
    endpoint = "https://example.org/rail"
    listing = f'"{name}" version "1" at "{endpoint}"'
    reason = 'for "Times" · Unverified rationale "Closer than flights"'
    rows = ('Registry lead 1   "org.example/air" version "1" at "https://example.org/air". '
            'Use /explore 1 to review.\r\n'
            f'Registry lead 2   {listing}. Use /explore 2 to review.\r\n')
    note = f'Agent recommends registry lead 2   {reason}\r\n'

    def test_verified_recommendation_and_separate_setup_number(self):
        lead, reason = recommended_listing(self.rows + self.note, self.name, self.endpoint)
        self.assertEqual((lead[1], lead[2], reason), ("2", self.listing, self.reason))
        menu = f'Setup 3   Public registry · {self.listing}\r\n    Agent recommends this server {reason}\r\n'
        self.assertEqual(guided_selection(menu, self.listing, reason), "3")
        with self.assertRaises(AssertionError):
            guided_selection(menu.replace("flights", "other"), self.listing, reason)

    def test_no_selection_on_missing_wrong_duplicate_or_changed_evidence(self):
        for output in [self.rows, self.rows + self.note.replace("lead 2", "lead 1"),
                       self.rows + self.note * 2, self.rows * 2 + self.note,
                       self.rows.replace(self.endpoint, self.endpoint + "/other") + self.note]:
            with self.subTest(output=output), self.assertRaises(AssertionError):
                recommended_listing(output, self.name, self.endpoint)


class ArticleMatch(unittest.TestCase):
    article = "https://learn.microsoft.com/en-us/azure/azure-functions/"

    def test_plain_and_markdown_links(self):
        for template in ('{}', '"{}"', '<{}>', '[article]({})', '`{}`', r'\n{}.\n', '{}. Other', '{},"',
                         '**{}**', '*{}*', '__{}__', r'\"{}\"', r'\n**{}**.\n'):
            with self.subTest(template=template):
                self.assertTrue(mentions_article(template.format(self.article), self.article))

    def test_different_destinations(self):
        for template in ('{}next', '{}?query=x', '{}#topic', '{}2', '{}.md', '{}%20',
                         'https://example.org/{}', '{};x', '**{}#part**', '{}*rest', '_{}extra_'):
            with self.subTest(template=template):
                self.assertFalse(mentions_article(template.format(self.article), self.article))


class DepartureSetup(unittest.TestCase):
    writer = ('Unverified suggestion 1   "Meerkat" for "Write an Excel workbook with tabular rows" '
              'via "save_workbook"   "https://example.org/writer"\r\n')
    route = 'Local setup available. Use /workbook to choose the destination and review the built-in Excel writer.\r\n'

    def test_free_text_need_does_not_change_the_local_writer_route(self):
        check_initial_suggestions("")
        check_initial_suggestions(self.writer + self.route)
        check_initial_suggestions(self.writer.replace("tabular", r'\"tabular\"') + self.route)

    def test_wrong_writer_identity_fails_even_with_a_local_setup_hint(self):
        for before in (self.writer.replace("Meerkat", "other"),
                       self.writer.replace("save_workbook", "delete_workbook"),
                       self.writer.replace("Meerkat", "MeerKat")):
            with self.subTest(before=before), self.assertRaisesRegex(AssertionError, "Unexpected operation"):
                check_initial_suggestions(before + self.route)

    def test_unrelated_suggestions_cannot_borrow_a_workbook_route(self):
        # Even the original literal "excel" request needs the host's local route.
        unknown = 'Unverified suggestion 2   "meerkat" for "excel" via "save_workbook"   "https://example.org/other"\r\n'
        for before in (unknown, unknown + self.writer + self.route, self.writer + self.route + unknown):
            with self.subTest(before=before), self.assertRaisesRegex(AssertionError, "Unexpected operation"):
                check_initial_suggestions(before)


class DepartureSnapshot(unittest.TestCase):
    def setUp(self):
        heading = "Departures from Bern, Fri 2026-12-18:"
        self.cells = {"A1": "Time", "B1": "Destination", "C1": "Source", "D1": "Heading"}
        lines = [heading]
        for row, city in enumerate(("Zürich", "Basel", "Basel", "Luzern"), 2):
            line = f"- 22:00 IR to {city} (SBB) · platform 10"
            self.cells.update({f"A{row}": "22:00", f"B{row}": city,
                               f"C{row}": line, f"D{row}": heading})
            lines.append(line)
        self.digest = hashlib.sha256("\n".join(lines).encode()).hexdigest()

    def test_exact_ties_and_duplicates(self):
        verify_departures(self.cells, self.digest)

    def test_reordered_complete_rows(self):
        for col in "ABCD":
            a, b = col + "2", col + "3"
            self.cells[a], self.cells[b] = self.cells[b], self.cells[a]
        with self.assertRaisesRegex(AssertionError, "changed the order"):
            verify_departures(self.cells, self.digest)

    def test_extra_departures_require_the_complete_snapshot(self):
        for row in (6, 7):
            for col in "ABCD":
                self.cells[f"{col}{row}"] = self.cells[f"{col}5"]
        lines = [self.cells["D2"], *(self.cells[f"C{r}"] for r in range(2, 8))]
        digest = hashlib.sha256("\n".join(lines).encode()).hexdigest()
        self.assertEqual(verify_departures(self.cells, digest), 6)
        with self.assertRaisesRegex(AssertionError, "byte for byte"):
            verify_departures(self.cells, self.digest)
        self.cells["B7"] = "Basel"
        with self.assertRaisesRegex(AssertionError, "columns"):
            verify_departures(self.cells, digest)
        for col in "ABCD":
            del self.cells[f"{col}7"]
        with self.assertRaisesRegex(AssertionError, "byte for byte"):
            verify_departures(self.cells, digest)

    def test_too_few_departures_even_when_the_digest_matches(self):
        for col in "ABCD":
            del self.cells[f"{col}5"]
        lines = [self.cells["D2"], *(self.cells[f"C{r}"] for r in range(2, 5))]
        digest = hashlib.sha256("\n".join(lines).encode()).hexdigest()
        with self.assertRaisesRegex(AssertionError, "at least four"):
            verify_departures(self.cells, digest)

    def test_changed_suffix(self):
        self.cells["C3"] += "A"
        with self.assertRaisesRegex(AssertionError, "byte for byte"):
            verify_departures(self.cells, self.digest)


if __name__ == "__main__":
    unittest.main()
