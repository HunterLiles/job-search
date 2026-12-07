const job_form = document.getElementById("job-form");
const job_dialog = document.getElementById("job-dialog");
const job_details = document.getElementById("job-details");
const job_field = (name) => job_form.elements.namedItem(name);
const status_names = {
  opportunity: "Not submitted",
  applied: "Submitted",
  replied: "Responded",
  interview: "Interview",
  offer: "Offer",
  rejected: "Rejected",
  dismissed: "Dismissed",
};
let busy = false;

// NOTE : Tabs
function show_section(id) {
  document.querySelectorAll(".job-view").forEach((section) => {
    section.hidden = section.id !== id;
  });
}

async function api(path, options) {
  const response = await fetch(path, options);
  if (!response.ok) {
    const data = await response.json().catch(() => ({}));
    throw new Error(data.error || `HTTP ${response.status}`);
  }
  return response.status === 204 ? null : response.json();
}

// NOTE : Using the Rust api backend to pull job information
async function get_jobs() {
  return api("/api/jobs?view=all");
}

function set_field(element, selector, value) {
  const field = element.querySelector(selector);
  if (value === null || value === undefined || value === "") {
    field.remove();
    return;
  }
  field.textContent = value;
}

function clean_description(value) {
  return (value || "").replace(/^Check requirements(?:\r?\n|$)/, "");
}

function set_posting_link(link, value) {
  try {
    const url = new URL(value);
    if (url.protocol !== "https:" && url.protocol !== "http:") {
      throw new Error("Invalid listing URL");
    }
    link.href = url.href;
    link.target = "_blank";
    link.rel = "noopener noreferrer";
    link.hidden = false;
  } catch (error) {
    link.removeAttribute("href");
    link.hidden = true;
    console.error(error);
  }
}

function open_details(job) {
  const description = clean_description(job.description || job.summary);
  const notes = clean_description(job.notes);
  job_details.querySelector(".title").textContent = job.title;
  job_details.querySelector(".company").textContent = job.company;
  job_details.querySelector(".job-meta").textContent = [
    job.location,
    job.employment_type,
    job.compensation,
    status_names[job.status],
  ]
    .filter(Boolean)
    .join(" · ");
  job_details.querySelector(".job-dates").textContent = [
    job.posted_on && `Posted ${job.posted_on}`,
    job.added_on && `Added ${job.added_on}`,
    job.applied_on && `Applied ${job.applied_on}`,
  ]
    .filter(Boolean)
    .join(" · ");

  const description_section = job_details.querySelector(".description");
  description_section.hidden = !description;
  description_section.querySelector("p").textContent = description;
  const notes_section = job_details.querySelector(".notes");
  notes_section.hidden = !notes;
  notes_section.querySelector("p").textContent = notes;

  set_posting_link(job_details.querySelector(".application-url"), job.url);
  document.getElementById("edit-job").onclick = () => {
    job_details.close();
    open_editor(job);
  };
  job_details.showModal();
}

function create_job(job) {
  const template = document.getElementById("job-template");
  const element = template.content.cloneNode(true);

  set_field(element, ".title", job.title);
  set_field(element, ".company", job.company);
  set_field(element, ".location", job.location);
  set_field(element, ".employment-type", job.employment_type);
  set_field(element, ".compensation", job.compensation);
  set_field(
    element,
    ".job-date",
    job.posted_on
      ? `Posted ${job.posted_on}`
      : job.applied_on
        ? `Applied ${job.applied_on}`
        : `Added ${job.added_on}`,
  );
  element.querySelector(".status").dataset.status = job.status;
  set_field(element, ".status", status_names[job.status]);

  set_posting_link(element.querySelector(".application-url"), job.url);
  element.querySelector(".more-info").addEventListener("click", () => {
    open_details(job);
  });
  return element;
}

function render_jobs(jobs) {
  const postings = document.getElementById("jobs");
  const submitted = document.getElementById("submitted-jobs");
  const dismissed = document.getElementById("dismissed-jobs");
  postings.replaceChildren();
  submitted.replaceChildren();
  dismissed.replaceChildren();

  for (const job of jobs) {
    const element = create_job(job);
    if (job.status === "opportunity") postings.appendChild(element);
    else if (job.status === "dismissed") dismissed.appendChild(element);
    else submitted.appendChild(element);
  }
  for (const [container, message] of [
    [postings, "no postings"],
    [submitted, "none submitted"],
    [dismissed, "none dismissed"],
  ]) {
    if (container.childElementCount === 0) {
      const text = document.createElement("p");
      text.textContent = message;
      container.appendChild(text);
    }
  }
}

// NOTE : banner stats
function render_statistics(stats) {
  document.getElementById("applications").textContent = stats.applied;
  document.getElementById("response").textContent = stats.response_rate;
  document.getElementById("accepted").textContent = stats.offers;
}

async function refresh_dashboard() {
  const data = await get_jobs();
  render_jobs(data.jobs);
  render_statistics(data.counts);
}

function update_date_field() {
  job_field("applied_on").disabled = ["opportunity", "dismissed"].includes(
    job_field("status").value,
  );
}

function open_editor(job = null) {
  if (busy) return;
  job_form.reset();
  for (const name of [
    "id",
    "title",
    "company",
    "location",
    "url",
    "applied_on",
  ]) {
    job_field(name).value = job?.[name] || "";
  }
  job_field("notes").value = clean_description(job?.notes);
  job_field("status").value = job?.status || "opportunity";
  update_date_field();
  job_form.querySelector("h2").textContent = job
    ? "Edit Job Posting"
    : "Add Job Posting";
  document.getElementById("delete-job").hidden = !job;
  job_dialog.showModal();
}

async function save_changes(path, method, data) {
  if (busy) return;
  busy = true;
  job_form.querySelectorAll("button").forEach((button) => {
    button.disabled = true;
  });
  try {
    await api(path, {
      method,
      headers: { "Content-Type": "application/json" },
      body: data ? JSON.stringify(data) : undefined,
    });
    job_dialog.close();
    await refresh_dashboard();
  } catch (error) {
    console.error(error);
  } finally {
    busy = false;
    job_form.querySelectorAll("button").forEach((button) => {
      button.disabled = false;
    });
  }
}

job_form.addEventListener("submit", (event) => {
  event.preventDefault();
  const { id, ...data } = Object.fromEntries(new FormData(job_form));
  save_changes(id ? `/api/jobs/${id}` : "/api/jobs", id ? "PUT" : "POST", data);
});
document
  .getElementById("add-job")
  .addEventListener("click", () => open_editor());
document
  .getElementById("search-jobs")
  .addEventListener("click", async (event) => {
    const button = event.currentTarget;
    const status = document.getElementById("search-status");
    button.disabled = true;
    status.hidden = false;
    status.textContent = "Searching…";
    try {
      const { added } = await api("/api/search", { method: "POST" });
      status.textContent = `Added ${added} new ${added === 1 ? "posting" : "postings"}.`;
      await refresh_dashboard();
    } catch (error) {
      status.textContent = error.message;
    } finally {
      button.disabled = false;
    }
  });
document.getElementById("cancel-job").addEventListener("click", () => {
  job_dialog.close();
});
document.getElementById("delete-job").addEventListener("click", () => {
  if (confirm("Delete this posting?")) {
    save_changes(`/api/jobs/${job_field("id").value}`, "DELETE");
  }
});
job_dialog.addEventListener("cancel", (event) => {
  if (busy) event.preventDefault();
});
job_field("status").addEventListener("change", update_date_field);

async function load_verses() {
  const response = await fetch("/verses.json");
  if (!response.ok)
    throw new Error(`Could not load verses.json (${response.status})`);
  const { verses } = await response.json();

  const text = document.getElementById("verse-text");
  const reference = document.getElementById("verse-reference");
  const storage_key = "job-search-next-verse";
  let index = Number(localStorage.getItem(storage_key) ?? 0) % verses.length;

  function next_verse() {
    const verse = verses[index];
    text.textContent = verse.text;
    reference.textContent = `${verse.book} ${verse.chapter}:${verse.verse} (ESV)`;
    index = (index + 1) % verses.length;
    localStorage.setItem(storage_key, index);
  }

  document.getElementById("next-verse").addEventListener("click", next_verse);
  next_verse();
  document.getElementById("verses").hidden = false;
}

load_verses().catch(console.error);
refresh_dashboard().catch(console.error);
