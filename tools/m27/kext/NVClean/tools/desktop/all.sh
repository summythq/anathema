#!/bin/sh
# all.sh ("i" in the stick's folder "card"): the desktop on the card in one command: the Metal layer from here, in place of an older one, then desktop/i.
#
#     sudo sh /Volumes/NAME/card/i           install; if an older package is installed: update it, the changed shared cache stays as it is
#     sudo sh /Volumes/NAME/card/i undo      take the desktop back; the Metal layer stays, it does nothing by itself (metal/i undo removes it)
#     sudo sh /Volumes/NAME/card/i check     what is installed, and is it right?
#     sudo sh /Volumes/NAME/card/i ready     only looks: could it be installed on this disk?
#
# Cut off anywhere, it can be started again. MIT licence.
D=$(cd "$(dirname "$0")" && pwd); M=/private/var/db/anathema-metal
[ "$(id -u)" = 0 ] || { echo "This needs sudo:  sudo sh $0"; exit 1; }
[ -f "$D/metal/i" ] && [ -f "$D/desktop/i" ] || { echo "The folder on the stick is not complete. Nothing changed."; exit 1; }
[ "${1:-install}" = install ] || exec sh "$D/desktop/i" "$1" "$2"
if [ -d /private/var/db/anathema-desktop ]; then
	echo "The desktop on the card is installed. Bringing it up to this package:"
	sh "$D/desktop/i" check > /dev/null || { sh "$D/desktop/i" check; echo "Nothing changed."; exit 1; }
	sh "$D/metal/i" update && sh "$D/desktop/i" update || exit 1
	echo "UPDATED. It counts from the next start of macOS on."; exit 0; fi
sh "$D/desktop/i" ready "$2" || exit 1           # everything desktop/i can find wrong, before the Metal layer is touched
# an undo of the older package that was cut off while it deleted its own folder: the files were back before that
if [ -d "$M/old" ] && ! { [ -f "$M/i" ] && [ -f "$M/sums" ]; }; then rm -rf /private/var/db/anathema-metal; fi
if [ -d "$M/old" ] && ! { cmp -s "$M/sums" "$D/metal/sums" && sh "$M/i" check > /dev/null; }; then
	echo "An older Metal layer is installed: taking it back first."; sh "$M/i" undo || exit 1; fi
[ -d "$M/old" ] || sh "$D/metal/i" || { echo "The Metal layer could not be installed, so the desktop was not changed. This command can be started again."; exit 1; }
exec sh "$D/desktop/i" install "$2"
