// Une fenêtre de cookies qu'on ne peut pas cacher : on y répond « Tout refuser ». Jamais « Accepter ».
{
  const NO = /^(tout refuser|refuser tout|refuser|je refuse|continuer sans accepter|refuser et continuer|reject all|decline all|refuse all|continue without accepting)$/;
  const words = (one) => (one.innerText || one.value || "").replace(/[→>✕×]/g, "").replace(/\s+/g, " ").trim().toLowerCase();
  // Seulement dans une fenêtre posée sur la page et qui parle de cookies
  const asks = (one) => {
    if (/^consent\./.test(location.hostname)) return true;
    for (let box = one.parentElement; box && box !== document.body; box = box.parentElement) {
      const role = box.getAttribute("role");
      const above = box.matches("dialog,[aria-modal=true]") || role === "dialog" || role === "alertdialog" || getComputedStyle(box).position === "fixed";
      if (above && /cookie|traceur/i.test(box.innerText)) return true;
    }
    return false;
  };
  const end = Date.now() + 20000;
  const look = () => {
    for (const one of document.querySelectorAll("button,[role=button],input[type=submit],a")) {
      if (!NO.test(words(one)) || !one.checkVisibility({ visibilityProperty: true, opacityProperty: true }) || !asks(one)) continue;
      one.click();
      return;
    }
    if (Date.now() < end) setTimeout(look, 400);
  };
  setTimeout(look, 600);
}
