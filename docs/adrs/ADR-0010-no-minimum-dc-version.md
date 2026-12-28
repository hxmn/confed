# ADR-0010: Minimum supported DC version

Status: accepted. Was Q10 of design 05.

recommended 8.x+ (PAT support landed in 7.9;
8.x simplifies testing matrix).
*Decided differently:* no minimum version. Features are gated where they need one: the
admin commands need 8.4/9.1, the inline-comment API is verified on 9.x and warns on other
majors, and basic auth covers servers without PATs. Verified against Data Center 9.5.
