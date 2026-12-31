# Intent: sign-in with email and password

Status: **approved** (2026-12-30).

## Problem

A person reaches a company's books only by pasting a long key, which an
admin was shown once and had to pass on (entry 002). The web UI holds that
key in the tab and asks for it again in every new tab and after the browser
closes. That is fine for development but not for real users: people expect an
email and a password, a way to stay signed in, and a way back in when they
forget the password. 011 set this entry's number aside for it, to ship before
real users.

## Proposed outcome

- **A person signs in to a company with their email and password** and gets
  a session token. The browser sends the token as it sends a key today, and
  the token carries the person's role. The person's long-lived key never
  reaches the browser.
- **The first password, and a new one after a forgotten one, come from a
  setup code.** An admin adds a person's email, or asks for a new code, and
  the node shows a one-time setup code once, as it shows a key today. The
  admin passes it on, and the person picks a password with it. The node
  sends no email.
- **"Keep me signed in"** at sign-in. Unticked, the session ends after an
  hour without use or after 12 hours. Ticked, it never expires. Either way
  it ends at sign-out, when the person is revoked, and when their password
  changes or a new setup code is made.
- **An admin can cap how long the company's sessions last.** With a cap,
  "keep me signed in" lasts at most that long.
- **Keys stay.** An admin can still give a person a key, for scripts,
  imports and integrations, and the operator key does not change. Everything
  in use today keeps working after the upgrade.

## Who it is for

The people of a company and their accountant, signing in from the web UI.
Admins add people and make setup codes, from the UI or the command line. The
operator's work is unchanged.

## Decisions (maintainer, 2026-12-30)

1. **The password check lives on each server**, as an Argon2id hash in a
   file beside the server's other secrets, never in the books. Each email
   is kept there with its password. The books and their backups hold no
   password and no email, and a login can be erased. A person signs in on
   the server where their login was set up. A company's second server
   needs its own setup until the store (after 0.14.0) can carry logins
   between servers.
2. **Sign-in gives a session token** that the node can end, not the
   person's key.
3. **Setup codes from an admin**, for the first password and a forgotten
   one. No email sending.
4. **A login belongs to one company's person**, as a key does. An
   accountant in three companies on one server has three logins, each set
   up by that company's admin.
5. **The person chooses how long the session lasts**: "keep me signed in"
   means no time limit, within the admin's cap.
6. **Keys stay alongside passwords.**
7. **Its own release, 0.13.0.** Bank rules, suggestions and recurring
   entries become 0.14.0.

## Constraints

- The secrets rules of `auth.rs` (T41, M-32) cover passwords, setup codes
  and session tokens too. All three are long random secrets or are checked
  in constant time, are stored only as hashes, and are never logged,
  returned in an error, or shown in `Debug` output.
- The access list is still the one source of who may do what. A session is
  refused as soon as its person is revoked or their key's expiry passes,
  with no separate list to keep in step.
- Nothing replicates that didn't before. The books, the wire format and the
  access records stay as they are, so servers on 0.12.0 and 0.13.0 can run
  side by side.
- A signed-in session survives a restart and an upgrade of the server:
  a session with no time limit must not end because the node was updated.
- Network tests stay on loopback.

## How we will know it worked

- An admin adds a person's email and gets a setup code. With the code the
  person sets a password, signs in, and `me` answers their name and role. The
  same code then fails a second time.
- A wrong password, an unknown email, a used or replaced setup code, and an
  ended session are all refused alike, with nothing that says which.
- A session is refused after sign-out, after its person is revoked or their
  expiry passes, after a new password or setup code, after its idle or total
  time without the box ticked, and after the admin's cap.
- A ticked session still works after the server restarts and after an
  upgrade from 0.12.0.
- A person's key, the operator key and a session all work on the same
  server, each with its own role.
- No password, code, token, or hash of one, appears in a log, an error, a
  `Debug` output, the books or a backup of the books.

## Not in this work

- **Limits on guessing passwords** at the sign-in endpoint, which anyone can
  reach: wait times, lockout, rules per email or per address. They are **to
  be decided later, before real users** (maintainer, 2026-12-30). Until
  then only the existing per-address request limit (H-2) applies.
- Multi-factor sign-in, sign-in with Google or other providers, and email
  sent by the node.
- One login across several companies or across a company's servers.

## Open questions for the plan

- Where the admin's cap is kept. As a record in the books it would be the
  same on every server of the company. As a setting on each server it would
  sit beside the logins.
- What the setup code looks like (length, how long it lasts unused), and
  whether the command line can make one as `user add` makes a key.
- How sessions are kept across restarts (hashes on disk), and how many one
  person may have at once.
- The rules for a password (at least 12 characters, no character-class
  rules) and the Argon2id settings, measured on the smallest server the
  installer supports.
- How the UI tells a session from a key, and how an older server answers a
  sign-in it does not know.
