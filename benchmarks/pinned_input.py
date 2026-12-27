# SPDX-License-Identifier: LGPL-3.0-or-later
"""Transport for pinned public inputs. Callers verify the bytes before installation."""
import re
import subprocess


def fetch(url, path, maximum):
    cmd = ['curl', '-fsSL', '--proto', '=https', '--proto-redir', '=https',
           '--max-time', '90', '--retry', '3', '--max-filesize', str(maximum), '-o', path]
    try:
        subprocess.run([*cmd, url], check=True)
    except subprocess.CalledProcessError:
        # raw.githubusercontent.com sometimes returns 503 for just one object.
        # Use GitHub's Contents API at exactly the same immutable revision.
        match = re.fullmatch(r'https://raw\.githubusercontent\.com/([\w.-]+/[\w.-]+)/([0-9a-f]{40})/([^?#]+)', url)
        if not match:
            raise
        repo, commit, name = match.groups()
        api = f'https://api.github.com/repos/{repo}/contents/{name}?ref={commit}'
        subprocess.run([*cmd, '-H', 'Accept: application/vnd.github.raw+json', api], check=True)
