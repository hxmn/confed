# CHOICE-0006: Two rounds of moving comments

**Status:** pending

**Question:** ADR-0013 and SPEC-0001 were published on `main` with one entry per comment while a second
round, for the full rules, was gathering the same comments into broader entries. Which set does the code
link to?

**Options:** keep the first set and rework the second round to link to it; merge the two entry by entry;
or supersede the first with the second.

**Chosen:** supersede. [ADR-0021](../adrs/ADR-0021-small-decisions.md) and SPEC-0002 to SPEC-0005 also
cover the private docs and the tests, and one fact has one entry. ADR-0013 and SPEC-0001 keep their
numbers and text.

**If changed:** link the code to the entries of ADR-0013 and SPEC-0001 again, by the places each names.
