const number = new URLSearchParams(location.search).get("number");
if (/^[1-9]\d?$/.test(number) && Number(number) <= 32) {
  document.getElementById("number").textContent = number;
}
