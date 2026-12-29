FROM node:22-bookworm-slim
ENV NODE_ENV=production STATIC_DIR=/app/public
WORKDIR /app
COPY apps/api/package.json apps/api/package-lock.json ./
RUN npm ci --omit=dev
COPY apps/api/src ./src
COPY apps/web/public ./public
USER node
EXPOSE 3000
CMD ["node", "src/main.js"]
