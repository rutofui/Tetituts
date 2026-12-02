const number = new URLSearchParams(location.search).get("number");
if (/^[1-9]\d{0,4}$/.test(number) && Number(number) <= 65535) {
  const label = document.getElementById("number");
  label.textContent = number;
  label.style.fontSize = `min(96px, ${150 / number.length}vw)`;
}
