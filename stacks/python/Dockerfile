FROM python:3.13-slim
WORKDIR /app
COPY pyproject.toml ./
COPY src ./src
ENV PYTHONPATH=/app/src
EXPOSE 8080
ENTRYPOINT ["python3", "-m", "webhook_ingestor.app"]
