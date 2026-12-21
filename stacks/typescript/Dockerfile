FROM node:24-slim
WORKDIR /app
COPY package.json tsconfig.json ./
COPY src ./src
EXPOSE 8080
ENTRYPOINT ["node", "src/server.ts"]
