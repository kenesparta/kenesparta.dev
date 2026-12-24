"""SECURITY.md SEC-004 and SEC-057.

Every response carries the security headers. The pages are plain HTML with no
script, and their Content-Security-Policy refuses every script. The policy is
enforced, so the browser half matters most: each page must load its stylesheet,
fonts and images under it, and the links must work. A policy that breaks any of
those fails here, not in production.
"""

import json
import re

import pytest
from playwright.sync_api import APIRequestContext, ConsoleMessage, Page, Request, expect

PAGE_POLICY = (
    "default-src 'none'; style-src 'self'; img-src 'self' https://cdn.kenesparta.dev; "
    "font-src https://cdn.kenesparta.dev; base-uri 'none'; form-action 'none'; "
    "frame-ancestors 'none'"
)
FALLBACK_POLICY = "default-src 'none'; frame-ancestors 'none'"

# /no-such-page is the rendered 404.
PAGES = ["/", "/about", "/experience", "/projects", "/blog", "/no-such-page"]

# The image adds a content hash to the name; `make dev/run` does not.
STYLESHEET = re.compile(r'<link rel="stylesheet" href="(/assets/kenespartadev(\.[0-9a-f]+)?\.css)">')

# Only genuine policy violations and uncaught exceptions. A bare console-error
# filter would also catch e.g. Chromium logging the 404 status of a not-found
# page's own document.
CSP_WORDING = re.compile(
    r"content security policy|content-security-policy|refused to (load|execute|apply|connect|frame)",
    re.IGNORECASE,
)


def watch(page: Page) -> list[str]:
    """Policy violations, page errors and requests that only a script makes."""
    problems: list[str] = []

    def on_console(msg: ConsoleMessage) -> None:
        if CSP_WORDING.search(msg.text):
            problems.append(msg.text)

    def on_request(request: Request) -> None:
        if request.resource_type in {"script", "fetch", "xhr", "websocket"}:
            problems.append(f"{request.resource_type}: {request.url}")

    page.on("console", on_console)
    page.on("pageerror", lambda err: problems.append(f"pageerror: {err}"))
    page.on("request", on_request)
    return problems


def first_post_path(api: APIRequestContext) -> str | None:
    """The first published post's path, or None when the database has none.

    Posts are drafts until their author publishes them — the suite must not
    depend on this machine's content.
    """
    match = re.search(r'href="(/blog/[^"]+)" class="post-link"', api.get("/blog").text())
    return match[1] if match else None


def assert_loads_cleanly(page: Page, path: str) -> None:
    problems = watch(page)
    page.goto(path, wait_until="networkidle")
    # An unstyled page would have the browser's own margin.
    expect(page.locator("body")).to_have_css("margin", "0px")
    assert problems == [], "\n".join(problems)


@pytest.mark.parametrize("path", PAGES)
def test_a_page_carries_the_policy_and_the_headers(api: APIRequestContext, path: str) -> None:
    h = api.get(path).headers
    assert h["content-security-policy"] == PAGE_POLICY
    assert h["x-content-type-options"] == "nosniff"
    assert h["x-frame-options"] == "DENY"
    assert h["referrer-policy"] == "strict-origin-when-cross-origin"
    assert h["strict-transport-security"].startswith("max-age=63072000")
    assert h["cross-origin-opener-policy"] == "same-origin"


def test_non_page_responses_get_the_fallback_policy(api: APIRequestContext) -> None:
    for path in ["/sitemap.xml", "/feed.xml", "/llms.txt", "/robots.txt"]:
        h = api.get(path).headers
        assert h["content-security-policy"] == FALLBACK_POLICY, path
        assert h["x-content-type-options"] == "nosniff", path
    redirect = api.get("/blog/", max_redirects=0)
    assert redirect.headers["content-security-policy"] == FALLBACK_POLICY


@pytest.mark.parametrize("path", PAGES)
def test_a_page_is_plain_html(api: APIRequestContext, path: str) -> None:
    html = api.get(path).text()
    assert html.startswith("<!DOCTYPE html>")
    assert html.endswith("</html>")
    for marker in ["<!--", "<!>", 'id="leptos"', "/pkg/", "nonce", "modulepreload", "__RESOLVED"]:
        assert marker not in html, marker
    # The only scripts are data: JSON-LD for search engines.
    scripts = re.findall(r"<script([^>]*)>(.*?)</script>", html, re.DOTALL)
    for attributes, data in scripts:
        assert attributes == ' type="application/ld+json"'
        assert json.loads(data)["@context"] == "https://schema.org"
    assert len(scripts) == (1 if path in {"/", "/about"} else 0)


def test_the_stylesheet_is_kept_for_a_year_only_under_a_hashed_name(api: APIRequestContext) -> None:
    match = STYLESHEET.search(api.get("/").text())
    assert match
    css = api.get(match[1])
    assert css.status == 200
    assert css.headers["content-type"] == "text/css"
    expected = "public, max-age=31536000, immutable" if match[2] else "no-cache"
    assert css.headers["cache-control"] == expected


@pytest.mark.parametrize("path", PAGES)
def test_a_page_loads_under_the_enforced_policy(page: Page, path: str) -> None:
    assert_loads_cleanly(page, path)


def test_a_post_loads_under_the_enforced_policy(page: Page, api: APIRequestContext) -> None:
    path = first_post_path(api)
    if path is None:
        pytest.skip("no published posts in this database")
    assert_loads_cleanly(page, path)
    expect(page.locator("h1.post-title")).to_be_visible()
    # The post's own tags, which are written after the query.
    expect(page.locator('link[rel="canonical"]')).to_have_attribute("href", f"https://kenesparta.dev{path}")
    expect(page.locator('meta[property="og:type"]')).to_have_attribute("content", "article")


def test_the_policy_refuses_an_injected_script(page: Page) -> None:
    page.goto("/")
    ran = page.evaluate(
        """() => {
            const script = document.createElement("script");
            script.textContent = "window.injected = true";
            document.head.append(script);
            return window.injected === true;
        }"""
    )
    assert not ran


def test_links_load_the_next_page(page: Page, api: APIRequestContext, base_url: str) -> None:
    problems = watch(page)
    page.goto("/")
    page.get_by_role("link", name="About").click()
    expect(page).to_have_url(f"{base_url}/about")
    expect(page.locator(".nav-links__element--active")).to_have_text("About")
    page.get_by_role("link", name="Blog").click()
    expect(page).to_have_url(f"{base_url}/blog")

    path = first_post_path(api)
    if path is not None:
        page.locator(f'a.post-link[href="{path}"]').click()
        expect(page).to_have_url(f"{base_url}{path}")
        expect(page.locator("h1.post-title")).to_be_visible()
        page.get_by_role("link", name="Back to Blog").click()
        expect(page).to_have_url(f"{base_url}/blog")
    page.go_back()
    assert problems == [], "\n".join(problems)
