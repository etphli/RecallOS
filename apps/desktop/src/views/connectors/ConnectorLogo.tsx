import "./ConnectorLogo.css";

const assets = import.meta.glob<string>("./logos/*.{svg,png}", {
  eager: true,
  import: "default",
  query: "?url",
});
const logos = new Map(
  Object.entries(assets).map(([path, url]) => [
    path.slice("./logos/".length, path.lastIndexOf(".")),
    url,
  ]),
);

export function ConnectorLogo({ id, name }: { id: string; name: string }) {
  const src = logos.get(id);
  if (!src) return null;

  return (
    <span className="connector-logo">
      <img src={src} alt={name} width={20} height={20} />
    </span>
  );
}
