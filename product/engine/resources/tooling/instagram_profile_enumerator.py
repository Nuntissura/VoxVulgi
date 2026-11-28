import argparse
from contextlib import redirect_stderr
import io
import json
import os
import re
import sys
from itertools import islice
from datetime import timezone

# The app's verified download of the pinned instaloader wheel, when the runtime carries another
# release. The runtime Python ignores PYTHONPATH (its ._pth file), so the path is added here.
if os.environ.get("VOXVULGI_INSTALOADER_MODULE"):
    sys.path.insert(0, os.environ["VOXVULGI_INSTALOADER_MODULE"])

import instaloader


def _published_at_ms(date):
    if date.tzinfo is None:
        date = date.replace(tzinfo=timezone.utc)
    return int(date.timestamp() * 1000)


def _items(iterator, limit):
    return islice(iterator, limit) if limit else iterator


def _cookie_header(path):
    if not path:
        return {}
    with open(path, "r", encoding="utf-8") as source:
        return _parse_cookie_header(source.read())


def _parse_cookie_header(text):
    cookies = {}
    for part in text.split(";"):
        if "=" not in part:
            continue
        name, value = part.split("=", 1)
        name = name.strip()
        if name:
            cookies[name] = value.strip()
    return cookies


def _parse_netscape_cookies(text):
    # The sign-in window saves Netscape cookie text; keep only Instagram's own cookies.
    cookies = {}
    for line in text.splitlines():
        if line.startswith("#HttpOnly_"):
            line = line[len("#HttpOnly_"):]
        elif line.startswith("#") or not line.strip():
            continue
        fields = line.split("\t")
        if len(fields) != 7:
            return None
        domain = fields[0].lstrip(".").lower()
        if domain == "instagram.com" or domain.endswith(".instagram.com"):
            cookies[fields[5]] = fields[6]
    return cookies


_CURRENT_USER_URL = "https://www.instagram.com/api/v1/accounts/current_user/?edit=true"


def _instagram_current_user(cookies, user_agent):
    """Asks Instagram's own account endpoint about the session, because instaloader drops the
    answer's `require_login` flag. Signed out, Instagram answers 401 {"message": "Please wait a
    few minutes before you try again.", "require_login": true, "status": "fail"} (checked
    2026-11-28 with no cookies and with an invented session). Returns ("signed_in", username),
    ("signed_out", None), ("rate_limited", None) or (None, None) when the answer decides nothing."""
    import requests

    headers = {
        "User-Agent": user_agent,
        "X-IG-App-ID": "936619743392459",
        "X-Requested-With": "XMLHttpRequest",
        "Referer": "https://www.instagram.com/",
    }
    if cookies.get("csrftoken"):
        headers["X-CSRFToken"] = cookies["csrftoken"]
    try:
        response = requests.get(_CURRENT_USER_URL, headers=headers, cookies=cookies, allow_redirects=False, timeout=30)
    except Exception:
        return None, None
    if response.status_code == 429:
        return "rate_limited", None
    if response.is_redirect and "/accounts/login" in response.headers.get("location", ""):
        return "signed_out", None
    try:
        body = response.json()
    except ValueError:
        return None, None
    if not isinstance(body, dict):
        return None, None
    user = body.get("user")
    if response.status_code == 200 and isinstance(user, dict) and user.get("username"):
        return "signed_in", user["username"]
    if body.get("require_login") is True:
        return "signed_out", None
    return None, None


def _login_required(detail):
    # Only the HTTP status and fixed phrases are passed on: instaloader's own text can name the
    # signed-in account.
    status = re.search(r"\b([45]\d\d) [a-z]", detail)
    if detail == "require_login":
        reason = "Instagram says the saved sign-in is not signed in"
    elif "redirected to login page" in detail:
        reason = "Instagram sent the sign-in check to its login page"
    elif status:
        reason = f"Instagram answered the sign-in check with HTTP {status.group(1)}"
    elif detail.strip():
        reason = "the sign-in check failed"
    else:
        reason = "Instagram reported no signed-in account for the saved sign-in"
    return f"Instagram login required: {reason}. Sign in to Instagram in Options again."


def _verify_trial_cookie(loader, path):
    required = "Instagram login required: no Instagram sign-in is saved. Sign in to Instagram in Options."
    try:
        with open(path, "r", encoding="utf-8") as source:
            header = source.read().strip()
    except (OSError, UnicodeError):
        raise instaloader.LoginRequiredException(required) from None
    if header.startswith("{"):
        try:
            header = json.loads(header).get("cookie")
        except json.JSONDecodeError:
            raise instaloader.LoginRequiredException(required) from None
    if not isinstance(header, str):
        raise instaloader.LoginRequiredException(required)
    if "\r" in header or "\n" in header or "\t" in header:
        cookies = _parse_netscape_cookies(header)
        if cookies is None:
            raise instaloader.LoginRequiredException(required)
    else:
        cookies = _parse_cookie_header(header)
    if not cookies.get("sessionid"):
        raise instaloader.LoginRequiredException(required)
    provider_errors = io.StringIO()
    try:
        with redirect_stderr(provider_errors):
            loader.context.update_cookies(cookies)
            account = loader.test_login()
    except Exception as error:
        provider_errors.write(str(error))
        account = None
    if not account:
        detail = provider_errors.getvalue().lower()
        if any(reason in detail for reason in ("challenge", "checkpoint", "consent_required")):
            raise RuntimeError("Instagram requires a checkpoint in the supplied trial session")
        if any(reason in detail for reason in ("timeout", "timed out", "connection", "500 ", "502 ", "503 ", "504 ")):
            raise RuntimeError("Instagram session verification encountered a network error")
        # instaloader's check reports Instagram's signed-out answer (401 "Please wait a few
        # minutes …") without its require_login flag; Instagram's account endpoint decides.
        verdict, username = _instagram_current_user(cookies, getattr(loader.context, "user_agent", ""))
        if verdict == "signed_in":
            loader.context.username = username
            return
        if verdict == "signed_out":
            raise instaloader.LoginRequiredException(_login_required("require_login"))
        if verdict == "rate_limited" or any(reason in detail for reason in ("429", "rate limit", "too many requests")):
            raise RuntimeError("Instagram session verification was rate limited")
        raise instaloader.LoginRequiredException(_login_required(detail))
    loader.context.username = account


def _post_assets(post):
    if post.typename == "GraphSidecar":
        assets = [
            {
                "asset_index": index,
                "media_kind": "video" if node.is_video else "image",
                "download_url": node.video_url if node.is_video else node.display_url,
            }
            for index, node in enumerate(post.get_sidecar_nodes())
        ]
    else:
        assets = [
            {
                "asset_index": 0,
                "media_kind": "video" if post.is_video else "image",
                "download_url": post.video_url if post.is_video else post.url,
            }
        ]
    assets = [asset for asset in assets if asset["download_url"]]
    if not assets:
        raise RuntimeError(f"Instagram post {post.shortcode} returned no downloadable assets")
    return assets


def _post(post, kind):
    caption = (post.caption or "").strip()
    source_kind = "reel" if kind == "reel" else "p"
    return {
        "media_id": str(post.mediaid),
        "shortcode": post.shortcode,
        "kind": kind,
        "source_url": f"https://www.instagram.com/{source_kind}/{post.shortcode}/",
        "title": caption.splitlines()[0][:500] if caption else None,
        "description": caption or None,
        "creator_id": str(post.owner_id),
        "creator_name": post.owner_username,
        "published_at_ms": _published_at_ms(post.date_utc),
        "thumbnail_url": post.url,
        "duration_seconds": getattr(post, "video_duration", None),
        "assets": _post_assets(post),
    }


def _story(item, profile):
    caption = (item.caption or "").strip()
    return {
        "media_id": str(item.mediaid),
        "shortcode": item.shortcode,
        "kind": "story",
        "source_url": f"https://www.instagram.com/stories/{profile.username}/{item.mediaid}/",
        "title": caption.splitlines()[0][:500] if caption else None,
        "description": caption or None,
        "creator_id": str(item.owner_id),
        "creator_name": profile.username,
        "published_at_ms": _published_at_ms(item.date_utc),
        "thumbnail_url": item.url,
        "duration_seconds": getattr(item, "video_duration", None),
        "assets": [
            {
                "asset_index": 0,
                "media_kind": "video" if item.is_video else "image",
                "download_url": item.video_url if item.is_video else item.url,
            }
        ],
    }


def _public_reels(context, profile):
    if profile.is_private:
        raise instaloader.LoginRequiredException("Login required to access reels from a private Instagram profile")
    connection = None
    for entry in context.get_page_data(f"{profile.username}/reels/"):
        user = entry.get("xig_user_by_username") or {}
        if "polaris_clips_connection" not in user:
            continue
        if str(user.get("pk")) != str(profile.userid) or connection is not None:
            raise RuntimeError("Instagram public reels tab returned an unexpected profile or connection")
        connection = user["polaris_clips_connection"]
    if not isinstance(connection, dict) or not isinstance(connection.get("edges"), list):
        raise RuntimeError("Instagram public reels tab did not return a reel connection")
    page = connection.get("page_info")
    has_next_page = page.get("has_next_page") if isinstance(page, dict) else None
    if has_next_page is True:
        raise instaloader.LoginRequiredException(
            "Sign in to Instagram to refresh all reels. The public Reels page only provides the first page."
        )
    if has_next_page is not False:
        raise RuntimeError("Instagram public reels tab did not prove complete reel coverage")
    for edge in connection["edges"]:
        shortcode = edge["node"]["code"]
        post = instaloader.Post.from_shortcode(context, shortcode)
        if post.shortcode != shortcode or not post.is_video:
            raise RuntimeError("Instagram public reels tab returned an unexpected reel")
        yield post


def _profile_reels(context, profile, allow_public_page):
    try:
        reels = profile.get_reels()
    except instaloader.ProfileNotExistsException:
        if not allow_public_page or context.is_logged_in:
            raise
        yield from _public_reels(context, profile)
        return
    yield from reels
    # Instaloader also stops on an empty or repeated continuation page.
    page = (reels.freeze().remaining_data or {}).get("page_info")
    if not isinstance(page, dict) or page.get("has_next_page") is not False:
        raise RuntimeError("Instagram reels pagination ended before the provider confirmed the final page")


def main():
    if hasattr(sys.stdout, "reconfigure"):
        sys.stdout.reconfigure(encoding="utf-8")
    if hasattr(sys.stderr, "reconfigure"):
        sys.stderr.reconfigure(encoding="utf-8")
    parser = argparse.ArgumentParser()
    target = parser.add_mutually_exclusive_group(required=True)
    target.add_argument("--profile")
    target.add_argument("--post-shortcode")
    parser.add_argument("--post-kind", choices=["post", "reel"], default="post")
    parser.add_argument("--max-items", type=int, default=0)
    parser.add_argument("--include-posts", action="store_true")
    parser.add_argument("--include-reels", action="store_true")
    parser.add_argument("--public-reels-page", action="store_true")
    parser.add_argument("--include-stories", action="store_true")
    parser.add_argument("--session-file")
    parser.add_argument("--session-user")
    parser.add_argument("--cookie-header-file")
    parser.add_argument("--verified-auth-cookie-config")
    args = parser.parse_args()

    loader = instaloader.Instaloader(
        quiet=True,
        sleep=True,
        download_pictures=False,
        download_videos=False,
        download_video_thumbnails=False,
        download_geotags=False,
        download_comments=False,
        save_metadata=False,
        compress_json=False,
        max_connection_attempts=3,
        request_timeout=30.0,
    )
    if args.verified_auth_cookie_config:
        _verify_trial_cookie(loader, args.verified_auth_cookie_config)
    elif args.session_file:
        if not args.session_user:
            raise RuntimeError("session user is required with session file")
        loader.load_session_from_file(args.session_user, args.session_file)
    else:
        cookies = _cookie_header(args.cookie_header_file)
        if cookies:
            loader.context.update_cookies(cookies)
            login_user = loader.test_login()
            if login_user:
                loader.context.username = login_user

    if args.post_shortcode:
        post = instaloader.Post.from_shortcode(loader.context, args.post_shortcode)
        item = _post(post, args.post_kind)
        print(
            json.dumps(
                {
                    "provider": "instaloader",
                    "provider_version": instaloader.__version__,
                    "profile": {
                        "id": str(post.owner_id),
                        "username": post.owner_username,
                        "full_name": None,
                        "source_url": f"https://www.instagram.com/{post.owner_username}/",
                    },
                    "items": [item],
                    "capability_errors": {},
                },
                ensure_ascii=False,
            )
        )
        return

    profile = instaloader.Profile.from_username(loader.context, args.profile)
    limit = max(0, args.max_items)
    candidates = []
    capability_errors = {}
    if args.include_posts:
        try:
            candidates.extend(_post(post, "post") for post in _items(profile.get_posts(), limit))
        except Exception as error:
            capability_errors["posts"] = f"{type(error).__name__}: {error}"
    if args.include_reels:
        try:
            reels = _profile_reels(loader.context, profile, args.public_reels_page)
            candidates.extend(_post(post, "reel") for post in _items(reels, limit))
        except Exception as error:
            capability_errors["reels"] = f"{type(error).__name__}: {error}"
    if args.include_stories:
        try:
            for story in loader.get_stories(userids=[profile.userid]):
                candidates.extend(_story(item, profile) for item in _items(story.get_items(), limit))
        except Exception as error:
            capability_errors["stories"] = f"{type(error).__name__}: {error}"

    by_media_id = {}
    for item in candidates:
        current = by_media_id.get(item["media_id"])
        if current is None or item["kind"] == "reel":
            by_media_id[item["media_id"]] = item
    items = sorted(
        by_media_id.values(), key=lambda item: item.get("published_at_ms") or 0, reverse=True
    )
    if limit:
        items = items[:limit]
    print(
        json.dumps(
            {
                "provider": "instaloader",
                "provider_version": instaloader.__version__,
                "profile": {
                    "id": str(profile.userid),
                    "username": profile.username,
                    "full_name": profile.full_name,
                    "source_url": f"https://www.instagram.com/{profile.username}/",
                },
                "items": items,
                "source_complete": not limit and not capability_errors,
                "requested_limit": limit or None,
                "capability_errors": capability_errors,
            },
            ensure_ascii=False,
        )
    )


if __name__ == "__main__":
    try:
        main()
    except Exception as error:
        print(json.dumps({"error": str(error), "type": type(error).__name__}), file=sys.stderr)
        raise
