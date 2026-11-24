import contextlib
import importlib.util
import io
import json
from pathlib import Path
import sys
import types
import unittest
from unittest.mock import patch
from datetime import datetime, timezone

FAKE = types.SimpleNamespace(__version__="test")
with patch.dict(sys.modules, {"instaloader": FAKE}):
    spec = importlib.util.spec_from_file_location("enumerator", Path(__file__).with_name("instagram_profile_enumerator.py"))
    enumerator = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(enumerator)


class EnumerationTests(unittest.TestCase):
    def run_profile(self, limit=0, fail=False, reels=None):
        def posts():
            for number in range(1701):
                if fail and number == 800:
                    raise RuntimeError("provider page failed")
                yield {"media_id": str(number), "kind": "post", "published_at_ms": number + 1}
        profile = types.SimpleNamespace(
            userid=1, username="fixture", full_name="Fixture", get_posts=posts, get_reels=lambda: reels
        )
        loader = types.SimpleNamespace(context=types.SimpleNamespace(is_logged_in=True))
        fake = types.SimpleNamespace(__version__="test", Instaloader=lambda **_: loader,
            Profile=types.SimpleNamespace(from_username=lambda *_: profile))
        output = io.StringIO()
        include = "--include-reels" if reels is not None else "--include-posts"
        with patch.object(enumerator, "instaloader", fake), patch.object(enumerator, "_post", lambda post, _: post), patch.object(sys, "argv", ["enumerator", "--profile", "fixture", include, "--max-items", str(limit)]), contextlib.redirect_stdout(output):
            enumerator.main()
        return json.loads(output.getvalue())

    def test_full_source_exceeds_old_caps_and_is_newest_first(self):
        result = self.run_profile()
        self.assertEqual(len(result["items"]), 1701)
        self.assertTrue(result["source_complete"])
        self.assertEqual(result["items"][0]["media_id"], "1700")
        self.assertEqual(result["items"][-1]["media_id"], "0")

    def test_explicit_limit_is_truthfully_incomplete(self):
        result = self.run_profile(37)
        self.assertEqual(len(result["items"]), 37)
        self.assertFalse(result["source_complete"])
        self.assertEqual(result["requested_limit"], 37)

    def test_provider_page_error_preserves_partial_evidence_without_full_claim(self):
        result = self.run_profile(fail=True)
        self.assertEqual(len(result["items"]), 800)
        self.assertFalse(result["source_complete"])
        self.assertIn("provider page failed", result["capability_errors"]["posts"])

    def test_reels_requires_an_explicit_final_page_after_the_iterator_stops(self):
        class Reels:
            def __init__(self, page):
                self.page = page

            def __iter__(self):
                yield {"media_id": "1", "kind": "reel", "published_at_ms": 10}
                yield {"media_id": "2", "kind": "reel", "published_at_ms": 20}

            def freeze(self):
                return types.SimpleNamespace(remaining_data={"page_info": self.page})

        for page, complete in (
            ({"has_next_page": False}, True), ({"has_next_page": True}, False), ({}, False)
        ):
            with self.subTest(page=page):
                result = self.run_profile(reels=Reels(page))
                self.assertEqual([item["media_id"] for item in result["items"]], ["2", "1"])
                self.assertEqual(result["source_complete"], complete)
                if complete:
                    self.assertEqual(result["capability_errors"], {})
                else:
                    self.assertIn("final page", result["capability_errors"]["reels"])

    def test_naive_utc_timestamp_does_not_use_machine_timezone(self):
        expected = int(datetime(2026, 10, 25, tzinfo=timezone.utc).timestamp() * 1000)
        self.assertEqual(enumerator._published_at_ms(datetime(2026, 10, 25)), expected)

    def test_public_reels_accepts_an_explicit_empty_final_page(self):
        profile = types.SimpleNamespace(username="fixture", userid=1, is_private=False)
        connection = {"edges": [], "page_info": {"has_next_page": False}}
        with patch.object(enumerator, "instaloader", FAKE):
            context = types.SimpleNamespace(get_page_data=lambda _: [
                {"xig_user_by_username": {"pk": "1", "polaris_clips_connection": connection}}
            ])
            self.assertEqual(list(enumerator._public_reels(context, profile)), [])

    def test_public_reels_requires_exact_identity_and_complete_coverage(self):
        profile = types.SimpleNamespace(username="fixture", userid=1, is_private=False)
        for profile_id, connection, message in (
            ("2", {"edges": [], "page_info": {"has_next_page": False}}, "unexpected profile"),
            ("1", {"edges": [], "page_info": {}}, "complete reel coverage"),
        ):
            with self.subTest(profile_id=profile_id, connection=connection):
                context = types.SimpleNamespace(get_page_data=lambda _: [
                    {"xig_user_by_username": {"pk": profile_id, "polaris_clips_connection": connection}}
                ])
                with self.assertRaisesRegex(RuntimeError, message):
                    list(enumerator._public_reels(context, profile))

    def test_public_reels_reports_when_sign_in_is_required_to_continue(self):
        class LoginRequired(Exception):
            pass

        profile = types.SimpleNamespace(username="fixture", userid=1, is_private=False)
        connection = {
            "edges": [{"node": {"code": "known"}}],
            "page_info": {"has_next_page": True, "end_cursor": "opaque"},
        }
        context = types.SimpleNamespace(get_page_data=lambda _: [
            {"xig_user_by_username": {"pk": "1", "polaris_clips_connection": connection}}
        ])
        with patch.object(enumerator, "instaloader", types.SimpleNamespace(LoginRequiredException=LoginRequired)):
            with self.assertRaisesRegex(LoginRequired, "Sign in to Instagram to refresh all reels"):
                list(enumerator._public_reels(context, profile))

    def test_public_reels_fallback_only_handles_missing_profile_from_anonymous_lookup(self):
        class MissingProfile(Exception):
            pass

        loader = types.SimpleNamespace(ProfileNotExistsException=MissingProfile)
        context = types.SimpleNamespace(is_logged_in=False)
        with patch.object(enumerator, "instaloader", loader), patch.object(
            enumerator, "_public_reels", return_value=["public"]
        ) as fallback:
            class FinalReelPage:
                def __iter__(self):
                    yield "standard"

                def freeze(self):
                    return types.SimpleNamespace(remaining_data={"page_info": {"has_next_page": False}})

            profile = types.SimpleNamespace(get_reels=FinalReelPage)
            self.assertEqual(list(enumerator._profile_reels(context, profile, True)), ["standard"])
            fallback.assert_not_called()
            for error, logged_in, allow_public in (
                (RuntimeError("HTTP 429"), False, True),
                (MissingProfile(), True, True),
                (MissingProfile(), False, False),
            ):
                def fail():
                    raise error
                profile.get_reels = fail
                context.is_logged_in = logged_in
                with self.assertRaises(type(error)):
                    list(enumerator._profile_reels(context, profile, allow_public))
            fallback.assert_not_called()
            context.is_logged_in = False
            self.assertEqual(list(enumerator._profile_reels(context, profile, True)), ["public"])
            fallback.assert_called_once_with(context, profile)


if __name__ == "__main__":
    unittest.main()
