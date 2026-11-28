import contextlib
import importlib.util
import io
import json
from pathlib import Path
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch


with patch.dict(sys.modules, {"instaloader": SimpleNamespace()}):
    spec = importlib.util.spec_from_file_location(
        "trial_enumerator", Path(__file__).with_name("instagram_profile_enumerator.py")
    )
    enumerator = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(enumerator)


class TrialAuthenticationTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.config = Path(directory.name, "cookie.txt")
        self.context = SimpleNamespace(username=None, update_cookies=Mock())
        self.login = Mock(return_value=None)
        self.profile_lookup = Mock(return_value=SimpleNamespace(
            userid=1, username="profile", full_name=None, get_posts=lambda: [],
        ))
        self.loader = SimpleNamespace(context=self.context, test_login=self.login)
        self.provider = SimpleNamespace(
            __version__="fixture",
            Instaloader=lambda **_: self.loader,
            Profile=SimpleNamespace(from_username=self.profile_lookup),
            LoginRequiredException=ValueError,
        )
        self.errors = io.StringIO()
        # Instagram's account endpoint; no test reaches the network.
        self.current_user = Mock(return_value=(None, None))
        stub = patch.object(enumerator, "_instagram_current_user", self.current_user)
        stub.start()
        self.addCleanup(stub.stop)

    def enumerate_profile(self, *args):
        output = io.StringIO()
        argv = ["enumerator", "--profile", "profile", "--include-posts", *args]
        with (
            patch.object(enumerator, "instaloader", self.provider),
            patch.object(sys, "argv", argv),
            contextlib.redirect_stdout(output),
            contextlib.redirect_stderr(self.errors),
        ):
            enumerator.main()
        return json.loads(output.getvalue())

    def test_rejected_cookie_does_not_enumerate_public_profile(self):
        self.config.write_text("sessionid=fixture", encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "Instagram login required"):
            self.enumerate_profile("--verified-auth-cookie-config", str(self.config))
        self.login.assert_called_once()
        self.profile_lookup.assert_not_called()

    def test_verified_cookie_reaches_the_requested_profile(self):
        self.config.write_text(json.dumps({"cookie": "sessionid=fixture"}), encoding="utf-8")
        self.login.return_value = "session-account"
        result = self.enumerate_profile("--verified-auth-cookie-config", str(self.config))
        self.context.update_cookies.assert_called_once_with({"sessionid": "fixture"})
        self.profile_lookup.assert_called_once_with(self.context, "profile")
        self.assertTrue(result["source_complete"])
        self.assertNotIn("session-account", json.dumps(result))

    def test_sign_in_window_session_reaches_the_requested_profile(self):
        # The sign-in window saves Netscape cookie text; only Instagram's own cookies are used.
        netscape = "\n".join([
            "# Netscape HTTP Cookie File",
            ".instagram.com\tTRUE\t/\tTRUE\t1893456000\tsessionid\tfixture",
            "#HttpOnly_.instagram.com\tTRUE\t/\tTRUE\t1893456000\tcsrftoken\tcsrf",
            ".facebook.com\tTRUE\t/\tTRUE\t1893456000\tc_user\tforeign",
        ])
        self.config.write_text(json.dumps({"cookie": netscape}), encoding="utf-8")
        self.login.return_value = "session-account"
        result = self.enumerate_profile("--verified-auth-cookie-config", str(self.config))
        self.context.update_cookies.assert_called_once_with({"sessionid": "fixture", "csrftoken": "csrf"})
        self.assertTrue(result["source_complete"])

    def test_sign_in_window_session_without_sessionid_is_refused(self):
        netscape = ".instagram.com\tTRUE\t/\tTRUE\t1893456000\tcsrftoken\tcsrf"
        self.config.write_text(json.dumps({"cookie": netscape}), encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "Instagram login required"):
            self.enumerate_profile("--verified-auth-cookie-config", str(self.config))
        self.login.assert_not_called()

    def test_rate_limit_is_retryable_without_echoing_session_detail(self):
        self.config.write_text("sessionid=fixture", encoding="utf-8")
        self.login.side_effect = lambda: print("429 fixture-session-account", file=sys.stderr)
        with self.assertRaisesRegex(RuntimeError, r"^Instagram session verification was rate limited$"):
            self.enumerate_profile("--verified-auth-cookie-config", str(self.config))
        self.profile_lookup.assert_not_called()
        self.assertNotIn("fixture-session-account", self.errors.getvalue())

    def please_wait(self):
        # instaloader 4.16 word for word: Instagram's answer to a session it does not treat as
        # signed in (checked 2026-11-28 with no cookies and with an invented session).
        print(
            'Error when checking if logged in: JSON Query to graphql/query: 401 Unauthorized - "fail" status, '
            'message "Please wait a few minutes before you try again." when accessing https://www.instagram.com/graphql/query',
            file=sys.stderr,
        )

    def test_please_wait_with_require_login_is_a_signed_out_session(self):
        self.config.write_text("sessionid=fixture;csrftoken=csrf", encoding="utf-8")
        self.login.side_effect = self.please_wait
        self.current_user.return_value = ("signed_out", None)
        with self.assertRaisesRegex(ValueError, "^Instagram login required: Instagram says the saved sign-in is not signed in"):
            self.enumerate_profile("--verified-auth-cookie-config", str(self.config))
        self.assertEqual(self.current_user.call_args.args[0], {"sessionid": "fixture", "csrftoken": "csrf"})
        self.profile_lookup.assert_not_called()

    def test_account_endpoint_accepts_a_session_the_graphql_check_missed(self):
        self.config.write_text("sessionid=fixture", encoding="utf-8")
        self.login.side_effect = self.please_wait
        self.current_user.return_value = ("signed_in", "session-account")
        result = self.enumerate_profile("--verified-auth-cookie-config", str(self.config))
        self.assertEqual(self.context.username, "session-account")
        self.assertTrue(result["source_complete"])
        self.assertNotIn("session-account", json.dumps(result))

    def test_account_endpoint_rate_limit_is_retryable(self):
        self.config.write_text("sessionid=fixture", encoding="utf-8")
        self.login.side_effect = self.please_wait
        self.current_user.return_value = ("rate_limited", None)
        with self.assertRaisesRegex(RuntimeError, r"^Instagram session verification was rate limited$"):
            self.enumerate_profile("--verified-auth-cookie-config", str(self.config))

    def test_a_verified_session_does_not_ask_the_account_endpoint(self):
        self.config.write_text("sessionid=fixture", encoding="utf-8")
        self.login.return_value = "session-account"
        self.enumerate_profile("--verified-auth-cookie-config", str(self.config))
        self.current_user.assert_not_called()

    def test_rejected_sign_in_names_only_the_http_status(self):
        self.config.write_text("sessionid=fixture", encoding="utf-8")
        self.login.side_effect = lambda: print(
            "Error when checking if logged in: 403 Forbidden - fixture-session-account when accessing https://x",
            file=sys.stderr,
        )
        with self.assertRaises(ValueError) as caught:
            self.enumerate_profile("--verified-auth-cookie-config", str(self.config))
        message = str(caught.exception)
        self.assertTrue(message.startswith("Instagram login required: "))
        self.assertIn("HTTP 403", message)
        self.assertNotIn("fixture-session-account", message)

    def test_no_signed_in_account_is_named_as_the_reason(self):
        self.config.write_text("sessionid=fixture", encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "no signed-in account for the saved sign-in"):
            self.enumerate_profile("--verified-auth-cookie-config", str(self.config))

    def test_public_profile_does_not_check_a_session(self):
        self.assertTrue(self.enumerate_profile()["source_complete"])
        self.login.assert_not_called()


if __name__ == "__main__":
    unittest.main()
