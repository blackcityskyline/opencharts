import { useRef, type FormEvent } from "react";
import { Button } from "@/components/ui/button";

/** Read the password from the form DOM, not only React state, so autofill wins. */
export function passwordFromEvent(event: FormEvent<HTMLFormElement>, fallback = ""): string {
  const value = new FormData(event.currentTarget).get("password");
  return typeof value === "string" ? value : fallback;
}

export function PasswordForm({
  password,
  onPasswordChange,
  onSubmit,
  error,
  busy,
}: {
  password: string;
  onPasswordChange: (value: string) => void;
  onSubmit: (value: string) => void;
  error: string | null;
  busy: boolean;
}) {
  const input = useRef<HTMLInputElement>(null);
  return (
    <>
      <label className="block text-xs" htmlFor="ocd-password">
        Password
      </label>
      <input
        ref={input}
        id="ocd-password"
        name="password"
        type="password"
        autoFocus
        autoComplete="current-password"
        value={password}
        onChange={(event) => onPasswordChange(event.target.value)}
        onKeyDown={(event) => {
          if (event.key === "Enter") {
            event.preventDefault();
            onSubmit(input.current?.value ?? password);
          }
        }}
        className="h-9 w-full rounded-md border border-input bg-background px-3 text-sm outline-none focus-visible:ring-2 focus-visible:ring-ring"
      />
      {error ? <p className="text-xs text-destructive">{error}</p> : null}
      <Button type="submit" className="w-full" disabled={busy}>
        Log in
      </Button>
    </>
  );
}
