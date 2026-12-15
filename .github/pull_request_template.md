## Handoff
- **Owner:** <the human or agent that owns this PR>
- **Spec:** <link to the spec or issue>
- **What changed:** <1–3 bullets>
- **How tested:** <commands / screenshots>
- **Risk:** green / yellow / red, with the reason
- **Secrets / PII touched?** no / yes, if yes say which env vars, never the values
- **Next:** <who picks it up, what they need>

## Security checklist
- [ ] Local pre-commit secret scan passed (no `--no-verify`)
- [ ] No new env vars without adding them to `.env.example` as placeholders
- [ ] No client-exposed secrets (`NEXT_PUBLIC_` / `EXPO_PUBLIC_` / `VITE_`)
- [ ] Under ~400 changed lines (or explained)
