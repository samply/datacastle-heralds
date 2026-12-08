#!/usr/bin/env python3
"""DataCastle Heralds — a guided tour in a real, visible browser.

Drives Chromium with Selenium through every use case, logging in through
Keycloak as different people and narrating with captions on the page:

  Act I    Carol (researcher, Frankfurt): catalogue, a locked task, PDFs
  Act II   Alice (researcher, Heidelberg): the cohort report pipeline
  Act III  Alice chats with the offline assistant about the data
  Act IV   Bob (viewer): may watch, may not run, may not open raw data
  Act V    The activity log: who did what, with which claims, and why allowed

Needs (Debian):  sudo apt-get install python3-selenium chromium-driver
and the demo stack:  make services auth serve-auth

  --speed 0.5   faster;  --speed 2 slower
  --step        wait for Enter in the terminal after every caption
"""

import argparse
import sys
import time
import urllib.request

from selenium import webdriver
from selenium.common.exceptions import (
    ElementNotInteractableException,
    StaleElementReferenceException,
    TimeoutException,
)
from selenium.webdriver.chrome.service import Service
from selenium.webdriver.common.action_chains import ActionChains
from selenium.webdriver.common.by import By
from selenium.webdriver.common.keys import Keys
from selenium.webdriver.support.ui import WebDriverWait

APP = "http://127.0.0.1:4180/"
CHECKS = {
    "oauth2-proxy (make auth)": "http://127.0.0.1:4180/ping",
    "Keycloak (make auth)": "http://127.0.0.1:8180/realms/datacastle/.well-known/openid-configuration",
    "herald (make serve-auth)": "http://127.0.0.1:3000/",
    "FHIR server (make services)": "http://127.0.0.1:8080/health",
    "report store (make services)": "http://127.0.0.1:8082/reports/",
}

# Captions and title cards live in an overlay injected into whatever page is
# shown, Keycloak's login page included.
OVERLAY_JS = """
const [html, kind] = arguments;
let o = document.getElementById('__theater');
if (!o) {
  o = document.createElement('div');
  o.id = '__theater';
  document.documentElement.appendChild(o);
  const s = document.createElement('style');
  s.textContent = `
    #__theater { position: fixed; z-index: 2147483647; pointer-events: none; transition: opacity .35s; opacity: 0;
                 font: 22px/1.45 system-ui, sans-serif; }
    #__theater.caption { left: 50%; bottom: 36px; transform: translateX(-50%); width: min(980px, 90vw);
                 background: rgba(18,18,28,.92); color: #fff; padding: 18px 26px; border-radius: 14px;
                 box-shadow: 0 10px 40px rgba(0,0,0,.35); }
    #__theater.caption b { color: #ffd479; }
    #__theater.card { inset: 0; display: grid; place-items: center; text-align: center;
                 background: radial-gradient(circle at 50% 40%, #2a2f5a, #0d0e18 70%); color: #fff; }
    #__theater.card .act { letter-spacing: .3em; color: #ff8a80; font-size: 18px; font-weight: 700; }
    #__theater.card h1 { font-size: 54px; margin: 12px 0 8px; }
    #__theater.card p { font-size: 22px; color: #c9cbe0; max-width: 900px; margin: 0 auto; }
    #__theater.card .castle { font-size: 80px; }
    .__spot { outline: 4px solid #ffd479 !important; outline-offset: 4px; border-radius: 10px;
              box-shadow: 0 0 0 10px rgba(255,212,121,.25) !important; transition: outline .2s; }`;
  document.documentElement.appendChild(s);
}
o.className = kind;
o.innerHTML = html;
o.style.opacity = html ? 1 : 0;
"""

SPOT_JS = """
document.querySelectorAll('.__spot').forEach(e => e.classList.remove('__spot'));
const el = arguments[0];
if (el) { el.scrollIntoView({block: 'center', behavior: 'smooth'}); el.classList.add('__spot'); }
"""


class Show:
    def __init__(self, driver, speed, step):
        self.d = driver
        self.speed = speed
        self.step = step

    # --- pacing and narration ------------------------------------------------------

    def pause(self, seconds):
        time.sleep(seconds * self.speed)

    def overlay(self, html, kind="caption"):
        try:
            self.d.execute_script(OVERLAY_JS, html, kind)
        except Exception:
            pass  # page is navigating; the next caption brings the overlay back

    def say(self, html, hold=None):
        """Caption at the bottom; held long enough to read."""
        print(f"  » {html.replace('<b>', '').replace('</b>', '')}")
        self.overlay(html)
        if self.step:
            input("    (Enter) ")
        else:
            words = len(html.split())
            self.pause(hold if hold is not None else max(2.8, words * 0.33))

    def hide(self):
        self.overlay("")

    def card(self, act, title, text, hold=4.5):
        print(f"\n== {act} {title}")
        self.overlay(f'<div><div class="castle">🏰</div><div class="act">{act}</div>'
                     f'<h1>{title}</h1><p>{text}</p></div>', "card")
        if self.step:
            input("    (Enter) ")
        else:
            self.pause(hold)
        self.hide()
        self.pause(0.6)

    # --- finding and touching things -------------------------------------------------

    def find(self, css, timeout=20):
        return WebDriverWait(self.d, timeout * max(self.speed, 1)).until(
            lambda d: d.find_element(By.CSS_SELECTOR, css))

    def until(self, js, timeout=60, *args):
        """Waits until a JavaScript expression returns something truthy."""
        return WebDriverWait(self.d, timeout).until(lambda d: d.execute_script(f"return ({js});", *args))

    def spot(self, css=None, hold=0.0):
        el = self.find(css) if css else None
        self.d.execute_script(SPOT_JS, el)
        self.pause(hold)

    def settle(self, css):
        """Waits until an element stops moving (smooth scrolling has finished)."""
        last = None
        for _ in range(40):
            rect = self.d.execute_script(
                "const r = document.querySelector(arguments[0])?.getBoundingClientRect(); return r && [r.x, r.y];", css)
            if rect is not None and rect == last:
                return
            last = rect
            time.sleep(0.08)

    def click(self, css, hold=0.9):
        """Spotlights an element, then clicks it (retrying if the page redraws it)."""
        self.spot(css, hold)
        self.settle(css)
        for _ in range(5):
            try:
                self.find(css).click()
                break
            except StaleElementReferenceException:
                time.sleep(0.2)
            except ElementNotInteractableException:
                self.d.execute_script("arguments[0].click()", self.find(css))
                break
        self.d.execute_script(SPOT_JS, None)

    def type_slowly(self, text, per_char=0.055):
        """Types into whatever has focus, like a person would."""
        for ch in text:
            ActionChains(self.d).send_keys(ch).perform()
            time.sleep(per_char * self.speed)

    # --- the app ------------------------------------------------------------------------

    def login(self, user, intro):
        self.find("#username")
        self.say(intro)
        self.click("#username", 0.3)
        self.type_slowly(user)
        self.click("#password", 0.3)
        self.type_slowly(user)
        self.pause(0.4)
        self.click("#kc-login", 0.4)
        self.find("#user .who")
        self.until("document.querySelector('#tasks .task, #tasks .empty, #gate')")
        self.pause(0.8)

    def logout(self):
        self.click("#logout", 0.6)
        try:
            # Keycloak asks for confirmation when logging out.
            WebDriverWait(self.d, 10).until(lambda d: d.find_elements(By.ID, "kc-logout") or d.find_elements(By.ID, "username"))
            if self.d.find_elements(By.ID, "kc-logout"):
                self.pause(0.8)
                self.d.find_element(By.ID, "kc-logout").click()
            self.find("#username", 15)
        except TimeoutException:
            self.d.delete_all_cookies()
            self.d.get(APP)
            self.find("#username")

    def start(self, name):
        """Clicks Start on a task and returns the id of the run it created."""
        before = self.d.execute_script("return [...document.querySelectorAll('.run')].map(r => r.dataset.run)")
        self.click(f"#run-{name}")
        return self.until(
            f"[...document.querySelectorAll('.run[data-run-name=\"{name}\"]')].map(r => r.dataset.run)"
            f".find(id => !arguments[0].includes(id))", 30, before)

    def status(self, run_id):
        return self.d.execute_script(
            "return document.querySelector(arguments[0])?.querySelector('.pill')?.className.split(' ')[1];",
            f"#run-card-{run_id}")

    def follow(self, run_id, captions, timeout=180):
        """Narrates the steps in order as the run reaches them (catching up if
        a step was quicker than its caption), until the run is done or waits
        for the chat. `captions` maps step ids to text."""
        said = 0
        order = list(captions)
        end = time.time() + timeout
        while time.time() < end:
            info = self.d.execute_script("""
                const card = document.querySelector(arguments[0]);
                if (!card) return null;
                const steps = [...card.querySelectorAll('.st')];
                return { status: card.querySelector('.pill').className.split(' ')[1],
                         labels: steps.map(s => s.lastChild.textContent.trim()),
                         reached: steps.filter(s => /done|active|failed/.test(s.className)).length };
            """, f"#run-card-{run_id}")
            if info:
                finished = info["status"] in ("succeeded", "failed", "waiting")
                while said < len(order):
                    label = order[said].replace("-", " ").replace("_", " ")
                    pos = info["labels"].index(label) if label in info["labels"] else -1
                    if pos < 0 or pos >= info["reached"]:
                        break
                    self.spot(f"#run-card-{run_id} .stepper")
                    self.say(captions[order[said]])
                    said += 1
                if finished and said >= len(order) or finished and info["status"] != "succeeded":
                    return info["status"]
                if finished:
                    continue
            time.sleep(0.3)
        raise TimeoutError(f"run {run_id} did not finish")

    def open_output(self, run_id, file_suffix, caption, hold=5):
        self.click(f'#run-card-{run_id} [data-output$="{file_suffix}"]', 1.0)
        self.until("document.getElementById('viewer').classList.contains('open') || "
                   "document.getElementById('toast').classList.contains('show')", 15)
        self.say(caption, hold)
        if self.d.execute_script("return document.getElementById('viewer').classList.contains('open')"):
            self.click("#viewer-close", 0.5)

    def chat(self, run_id, text, replies=1):
        agents = self.d.execute_script("return document.querySelectorAll(arguments[0]).length", f"#msgs-{run_id} .msg.agent")
        self.click(f"#chat-{run_id}", 0.4)
        self.type_slowly(text)
        self.pause(0.3)
        ActionChains(self.d).send_keys(Keys.ENTER).perform()
        self.until(f"document.querySelectorAll('#msgs-{run_id} .msg.agent').length >= {agents + replies}", 40)
        self.pause(0.6)
        self.d.execute_script(
            "const m = document.getElementById(arguments[0]); m.scrollTop = m.scrollHeight;", f"msgs-{run_id}")


def preflight():
    missing = []
    for name, url in CHECKS.items():
        try:
            urllib.request.urlopen(url, timeout=3)
        except urllib.error.HTTPError as e:
            if e.code >= 500:
                missing.append(name)
        except Exception:
            missing.append(name)
    if missing:
        sys.exit("Not running: " + ", ".join(missing) + "\nStart the stack with:  make services auth serve-auth")


def make_driver():
    opts = webdriver.ChromeOptions()
    opts.binary_location = "/usr/bin/chromium"
    for arg in ("--start-maximized", "--no-first-run", "--no-default-browser-check",
                "--disable-features=PasswordLeakDetection,TranslateUI", "--disable-infobars"):
        opts.add_argument(arg)
    opts.add_experimental_option("excludeSwitches", ["enable-automation"])
    opts.add_experimental_option("prefs", {"credentials_enable_service": False,
                                           "profile.password_manager_enabled": False})
    return webdriver.Chrome(service=Service("/usr/bin/chromedriver"), options=opts)


def tour(s):
    d = s.d
    d.get(APP)
    s.find("#username")
    s.card("", "DataCastle Heralds",
           "Data stays inside the castle. Heralds carry the work in, and every step they take is written down.", 5.5)

    # ---------------------------------------------------------------------------------
    s.card("ACT I", "Carol, researcher in Frankfurt",
           "Logging in, finding the right task, and a door that stays closed.")
    s.login("carol", "Everyone logs in through <b>Keycloak</b>, the hospital's login service. "
                     "This is Carol, a researcher at the Frankfurt site.")
    s.spot("#user", 0.3)
    s.say("Top right: who is logged in, their <b>role</b> and their <b>site</b> — straight from the login token.")
    s.spot("#tasks", 0.3)
    s.say("On the left is the task catalogue. Each task explains in plain words what it does, step by step.")
    s.spot("#locked-patient-report", 0.3)
    s.say("The cohort report is <b>locked</b> for Carol: the access rules allow it only for researchers at the "
          "Heidelberg site. The button isn't just hidden — the server would refuse too.")
    run = s.start("fhir2pdf")
    s.say("Carol starts <b>Patient summaries as PDF</b>. A run card appears with a step-by-step progress view.", 3)
    st = s.follow(run, {
        "patients": "Step 1: the local patient records are selected. Nothing is copied out.",
        "pdfs": "Step 2: a container renders the PDFs — <b>without network access</b>, it can only read its inputs.",
    })
    s.spot(f"#run-card-{run}", 0.3)
    s.say(f"Done{'' if st == 'succeeded' else ' (' + st + ')'}. The results are listed on the card.")
    s.open_output(run, "patient-001.pdf", "Results open right in the page. Here: one patient summary.")
    s.logout()

    # ---------------------------------------------------------------------------------
    s.card("ACT II", "Alice, researcher in Heidelberg",
           "A pipeline: collect, compute, report, deliver.")
    s.login("alice", "Now <b>Alice</b>, a researcher in Heidelberg.")
    s.spot('[data-task="patient-report"]', 0.3)
    s.say("For Alice the cohort report is available. Five steps: two to collect data, two to compute, one to deliver.")
    run = s.start("patient-report")
    s.follow(run, {
        "patients": "Collecting <b>100 patients</b> from the hospital's FHIR server, page by page.",
        "params": "Fetching the report settings — title, age groups, and the minimum group size of 5.",
        "statistics": "Computing the statistics in an offline container. Groups smaller than 5 are suppressed.",
        "report": "Rendering the PDF report, again offline.",
        "upload": "Delivering the report to the report store. Only the report leaves — not the patient data.",
    })
    s.spot(f"#run-card-{run}", 0.3)
    s.say("All five steps done, with an ETA along the way learned from earlier runs.")
    s.open_output(run, "report/report.pdf", "The finished report: age groups, gender and cities — aggregates only.", 6)
    s.d.get("http://127.0.0.1:8082/reports/")
    s.say("And it arrived in the <b>report store</b>, filed under the run's id.", 3.5)
    s.d.back()
    s.find("#user .who")

    # ---------------------------------------------------------------------------------
    s.card("ACT III", "An assistant session next to the data",
           "Like a coding agent: a session that runs in the background, pauses, and picks up where it left off.")
    s.spot('[data-task="data-chat"]', 0.3)
    s.say("Alice starts an assistant session. The assistant runs in a container <b>without network</b>, next to 100 patients.")
    run = s.start("data-chat")
    s.follow(run, {
        "patients": "First the data is collected, exactly like before.",
        "chat": "The second step only <b>sets up the session</b>. The run is done in seconds — the assistant keeps running in the background.",
    })
    s.until(f"document.querySelector('#chat-{run}') && document.querySelectorAll('#msgs-{run} .msg.agent').length > 0", 60)
    s.spot(f"#run-card-{run} .chat", 0.3)
    s.say("The session is <b>live</b>. Every message is stored as an event before the assistant even sees it.")
    s.chat(run, "how many patients are there?")
    s.pause(2.5)
    s.chat(run, "what is the average age?")
    s.pause(2.5)
    s.chat(run, "show me the age groups")
    s.say("It shows its work like a coding agent: which file it read, what it ran.", 3.5)
    s.chat(run, "what are the names of the patients?")
    s.say("Asked about individuals, it <b>refuses</b>: only aggregates leave the castle.", 4)
    s.chat(run, "bye")
    s.until(f"document.querySelector('#session-{run}')?.dataset.status === 'suspended'", 30)
    s.spot(f"#session-{run}", 0.3)
    s.say("Saying bye <b>pauses</b> the session: the container stops, but its memory stays in the session folder.", 4.5)
    s.say("Later, Alice comes back and simply writes again…", 2.5)
    s.chat(run, "what did I ask before?", replies=2)
    s.spot(f"#run-card-{run} .chat", 0.3)
    s.say("Her message <b>resumed</b> the session: a fresh container on the same session folder — and the assistant remembers.", 6)
    s.logout()

    # ---------------------------------------------------------------------------------
    s.card("ACT IV", "Bob, a viewer",
           "Watching is allowed. Touching raw data is not.")
    s.login("bob", "<b>Bob</b> is a viewer: he may follow what happens, but not run anything.")
    s.spot("#tasks", 0.3)
    s.say("Every task is locked for him.")
    rep = s.until("document.querySelector('.run[data-run-name=\"patient-report\"]')?.dataset.run")
    s.spot(f"#run-card-{rep}", 0.3)
    s.say("He can see Alice's runs and open the final report…")
    s.open_output(rep, "patients/patients.json", "…but opening the <b>raw patient data</b> is refused by the access rules.", 4.5)
    chat = s.until("document.querySelector('.run[data-run-name=\"data-chat\"]')?.dataset.run")
    s.spot(f"#run-card-{chat} .chat", 0.3)
    s.say("Alice's chat is readable, but only she could write in it.", 3.5)

    # ---------------------------------------------------------------------------------
    s.card("ACT V", "The activity log",
           "Everything you saw was computed from one append-only list of events.")
    s.click("#audit-toggle", 0.6)
    s.say("The <b>activity log</b>: every start, step, log line, chat message and result, in order.")
    row = s.until("[...document.querySelectorAll('#events .ev[data-type=\"ExecutionTaskCommand\"]')]"
                  ".filter(e => e.textContent.includes('alice started patient-report')).pop()?.dataset.event")
    s.click(f'#events .ev[data-event="{row}"]', 0.6)
    s.d.execute_script("document.querySelector(arguments[0] + ' pre')?.scrollIntoView({block:'start', behavior:'smooth'})",
                       f'#events .ev[data-event="{row}"]')
    s.say("Each start records <b>who</b> it was, the <b>claims</b> from their login token, "
          "and <b>which access rule</b> allowed it. The token itself is never stored.", 7)
    s.d.execute_script("const p = document.querySelector(arguments[0] + ' pre'); if (p) p.scrollTop = p.scrollHeight;",
                       f'#events .ev[data-event="{row}"]')
    s.pause(3)
    s.click("#audit-toggle", 0.4)

    s.card("", "Thank you",
           "Data stays in the castle · containers run offline · rules decide who may do what · "
           "and every step is on the record.", 6)


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--speed", type=float, default=1.0, help="pause multiplier (default 1.0)")
    ap.add_argument("--step", action="store_true", help="wait for Enter after each caption")
    ap.add_argument("--keep-open", action="store_true", help="leave the browser open at the end")
    args = ap.parse_args()

    preflight()
    driver = make_driver()
    try:
        tour(Show(driver, args.speed, args.step))
    except Exception:
        driver.save_screenshot("target/browser-theater-failed.png")
        print("screenshot of the failure: target/browser-theater-failed.png", file=sys.stderr)
        raise
    else:
        if args.keep_open:
            input("\nThe browser stays open. Press Enter to close it. ")
    finally:
        driver.quit()


if __name__ == "__main__":
    main()
