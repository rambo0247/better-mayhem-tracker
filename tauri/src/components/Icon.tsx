import { omit } from "solid-js";
import type { JSX } from "@solidjs/web";

export type IconProps = JSX.SvgSVGAttributes<SVGSVGElement>;

/** The 24-unit stroke frame every Lucide-style icon draws into. */
export default function Icon(props: IconProps) {
  const rest = omit(props, "children");
  return (
    <svg
      xmlns="http://www.w3.org/2000/svg"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      stroke-width="2"
      stroke-linecap="round"
      stroke-linejoin="round"
      width="1em"
      height="1em"
      {...rest}
    >
      {props.children}
    </svg>
  );
}
