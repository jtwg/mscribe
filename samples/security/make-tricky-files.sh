#!/bin/sh
# Creates the test file for the "hidden character" link in links.md.
#
# Its name contains U+202E (RIGHT-TO-LEFT OVERRIDE), which makes
# "fdp.command" display backwards, as if it were a PDF. It isn't committed
# to the repository, because such names show reversed in terminals, git and
# on GitHub. The script it creates only prints a message and isn't
# executable.
cd "$(dirname "$0")" || exit 1
printf '#!/bin/sh\necho harmless\n' > "$(printf '\342\200\256fdp.command')"
echo "Created the hidden-character test file in $(pwd)"
