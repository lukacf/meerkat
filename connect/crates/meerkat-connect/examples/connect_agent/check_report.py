"""Check the live workbook verifier's URL matching without making model calls."""
import unittest

from report import mentions_article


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


if __name__ == "__main__":
    unittest.main()
