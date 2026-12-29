import { Button } from "@/components/ui/button";

export function PasswordForm({
  password,
  onPasswordChange,
  onSubmit,
  error,
  busy,
}: {
  password: string;
  onPasswordChange: (value: string) => void;
  onSubmit: () => void;
  error: string | null;
  busy: boolean;
}) {
  return (
    <>
      <label className="block text-xs" htmlFor="ocd-password">
        Password
      </label>
      <input
        id="ocd-password"
        type="password"
        autoFocus
        autoComplete="current-password"
        value={password}
        onChange={(event) => onPasswordChange(event.target.value)}
        onKeyDown={(event) => {
          if (event.key === "Enter") {
            event.preventDefault();
            onSubmit();
          }
        }}
        className="h-9 w-full rounded-md border border-input bg-background px-3 text-sm outline-none focus-visible:ring-2 focus-visible:ring-ring"
      />
      {error ? <p className="text-xs text-destructive">{error}</p> : null}
      <Button type="submit" className="w-full" disabled={busy || !password}>
        Log in
      </Button>
    </>
  );
}
