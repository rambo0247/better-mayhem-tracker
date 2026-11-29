import Icon, { type IconProps } from "./Icon";

/* Game recording's stroke icons, based on Lucide (https://lucide.dev), ISC
   license. They sit apart from icons.tsx, whose set is pinned to v1's. */

export function BookmarkIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="m19 21-7-4-7 4V5a2 2 0 0 1 2-2h10a2 2 0 0 1 2 2v16z" />
    </Icon>
  );
}
