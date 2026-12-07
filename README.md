# Job Search Dashboard

This is my personal job search dashboard. At 6:30 AM system time, the Rust backend checks employer job boards for open U.S. internships and student-friendly part-time jobs. It verifies individual postings and ranks them using eligibility rules, all-MiniLM-L6-v2, and FLAN-T5 Base.

There is a small area where I show verses relating to faith and trust in Christ. A small reminder that all things will happen in his plan while on the search for a job. Each verse in stored in a json file that is then read to the html and javascript file.

The background is something I found online. Simple triangles drawn through Canvas2D in JS. The triangles fade in and out uniformally at different times from each other.

## Tech

- Frontend: **HTML**, **CSS**, **JS**
- Backend: **Rust**, **SQLite**, **Candle**

## Requirements

> Linux

- A current stable Rust toolchain with Cargo. On Arch Linux, the `rust` package provides both.
- A system C compiler and linker. On Arch Linux, `base-devel` provides these tools. Cargo uses them to build the bundled SQLite library.
- About 1.1 GB of disk space for the models, plus space for build output and the database.

Candle is the model runtime. It runs both models on the CPU inside the Rust backend, and Cargo builds it with the application.

## Model downloads

The backend downloads both models on the first search that finds eligible postings. It stores the files under `backend/models/` and reuses them on later searches. To download them ahead of time, run these commands from the repository root. They use the same Hugging Face revisions as the backend.

### all-MiniLM-L6-v2

```sh
curl -fL --fail-early --retry 3 --create-dirs \
  -o 'backend/models/minilm/#1' \
  'https://huggingface.co/sentence-transformers/all-MiniLM-L6-v2/resolve/1110a243fdf4706b3f48f1d95db1a4f5529b4d41/{config.json,tokenizer.json,model.safetensors}'
```

### FLAN-T5 Base

```sh
curl -fL --fail-early --retry 3 --create-dirs \
  -o 'backend/models/flan-t5/#1' \
  'https://huggingface.co/google/flan-t5-base/resolve/7bcac572ce56db69c1ea7c8af255c5d7c9672fc2/{config.json,tokenizer.json,model.safetensors}'
```

## Screenshots

| Job Postings                                     | Submitted Applications                               |
| ------------------------------------------------ | ---------------------------------------------------- |
| ![Job postings](screenshots/postings.png)        | ![Submitted applications](screenshots/submitted.png) |
| **Dismissed Postings**                           | **Add Job Posting**                                  |
| ![Dismissed postings](screenshots/dismissed.png) | ![Add job posting](screenshots/add-job.png)          |
