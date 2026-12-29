# SCENARIO-0082: Clone spaces with a borrowed credential

Someone who has one workspace clones more spaces of the same site.

- `clone --from` takes the site, the flavor, the user and the token of that workspace, and the new one
  then works by itself. Without it nothing is borrowed silently.
- The token goes only to the site it came from: another host or flavor is refused, a trailing slash is
  not another site. A revoked token is exit 3 before any folder is made. No output shows the token.
- `clone --all` reads every page of the space list, takes the global spaces, leaves finished ones
  alone, and records the one it could not clone without stopping.
- `clone --root` binds the workspace to a subtree, for later pulls too. A space's URL carries the base
  URL.
